use std::{
    io::BufReader,
    os::unix::{fs::symlink, net::UnixListener},
    path::{Path, PathBuf},
    thread::{self, JoinHandle},
};

use ctl_core::fixture::Suite;
use indoc::indoc;
use kiban_core::{
    plan::{ByteEdit, EditPlan, FileEditPlan},
    trust::TrustLevel,
};
use kiban_duplicates::refactor::{
    CloneSite, RefactorConfig, plan_extract_refactor, plan_extract_refactor_with_oracle,
};
use kiban_lsp_client::{
    CliLspOverride, ExecutionSurface, LspBridge, LspBridgeConfig, OffsetEncoding, ServerOverlay,
    transport::{read_framed_json, write_framed_json},
};
use kiban_syntax::lang::Language;
use serde_json::{Value, json};

use super::{
    LspTypeOracle, enrich_refactor_outcome, rename_symbol_edit_plan, resolve_contained_file,
    validate_contained_target_path,
};
use crate::commands::refactor::RefactorCliOutcome;

fn spawn_hint_server(listener: UnixListener) -> JoinHandle<()> {
    thread::spawn(move || {
        let Some((mut writer, cloned)) = listener
            .accept()
            .ok()
            .and_then(|(stream, _)| stream.try_clone().ok().map(|cloned| (stream, cloned)))
        else {
            return;
        };
        let mut reader = BufReader::new(cloned);
        let mut hover_calls = 0usize;
        while let Ok(Some(msg)) = read_framed_json(&mut reader) {
            let method = msg.get("method").and_then(Value::as_str).unwrap_or("");
            if method == "exit" {
                break;
            }
            let Some(id) = msg.get("id").and_then(Value::as_u64) else {
                continue;
            };
            let resp = match method {
                "initialize" => json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": { "capabilities": { "positionEncoding": "utf-8" } }
                }),
                "textDocument/hover" => {
                    hover_calls += 1;
                    if hover_calls == 1 {
                        let md = indoc! {"
                            ```ts
                            string
                            ```
                        "};
                        json!({
                            "jsonrpc": "2.0",
                            "id": id,
                            "result": { "contents": { "kind": "markdown", "value": md } }
                        })
                    } else {
                        json!({ "jsonrpc": "2.0", "id": id, "result": null })
                    }
                }
                "textDocument/inlayHint" => json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": [{ "position": { "line": 0, "character": 18 }, "label": "number" }]
                }),
                _ => json!({ "jsonrpc": "2.0", "id": id, "result": null }),
            };
            let _ = write_framed_json(&mut writer, &resp);
        }
    })
}

fn spawn_rust_oracle_and_rename_server(
    listener: UnixListener,
    uri_a: String,
    uri_b: String,
) -> JoinHandle<()> {
    thread::spawn(move || {
        let Some((mut writer, cloned)) = listener
            .accept()
            .ok()
            .and_then(|(stream, _)| stream.try_clone().ok().map(|cloned| (stream, cloned)))
        else {
            return;
        };
        let mut reader = BufReader::new(cloned);
        while let Ok(Some(msg)) = read_framed_json(&mut reader) {
            let method = msg.get("method").and_then(Value::as_str).unwrap_or("");
            if method == "exit" {
                break;
            }
            let Some(id) = msg.get("id").and_then(Value::as_u64) else {
                continue;
            };
            let resp = match method {
                "initialize" => json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": { "capabilities": { "positionEncoding": "utf-8" } }
                }),
                "textDocument/hover" => {
                    let md = indoc! {"
                        ```rust
                        let mut total: i64
                        ```
                    "};
                    json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": { "contents": { "kind": "markdown", "value": md } }
                    })
                }
                "textDocument/prepareRename" => json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": {
                        "range": {
                            "start": { "line": 0, "character": 7 },
                            "end": { "line": 0, "character": 12 }
                        },
                        "placeholder": "run_a"
                    }
                }),
                "textDocument/rename" => json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": {
                        "documentChanges": [
                            {
                                "textDocument": { "uri": uri_a, "version": null },
                                "edits": [{
                                    "range": {
                                        "start": { "line": 0, "character": 7 },
                                        "end": { "line": 0, "character": 12 }
                                    },
                                    "newText": "run_alpha"
                                }]
                            },
                            {
                                "textDocument": { "uri": uri_b, "version": null },
                                "edits": [{
                                    "range": {
                                        "start": { "line": 0, "character": 7 },
                                        "end": { "line": 0, "character": 12 }
                                    },
                                    "newText": "run_alpha"
                                }]
                            }
                        ]
                    }
                }),
                _ => json!({ "jsonrpc": "2.0", "id": id, "result": null }),
            };
            let _ = write_framed_json(&mut writer, &resp);
        }
    })
}

fn open_test_bridge(
    repo_root: PathBuf,
    lang: &str,
    server_id: &str,
    sock_path: &Path,
) -> LspBridge {
    let mut cfg = LspBridgeConfig::default();
    cfg.language_servers
        .insert(lang.to_owned(), vec![server_id.to_owned()]);
    cfg.servers.insert(
        server_id.to_owned(),
        ServerOverlay {
            socket: Some(format!("unix://{}", sock_path.display())),
            ..ServerOverlay::default()
        },
    );
    LspBridge::new(
        repo_root,
        cfg,
        ExecutionSurface::CliRefactor,
        CliLspOverride::ForceAuto,
        TrustLevel::Trusted,
    )
}

#[test]
fn enrich_refactor_replaces_placeholders_from_hover_and_inlay_hint() {
    let suite = Suite::new("cli-lsp-bridge-enrich");
    let repo = suite.scenario("repo");
    repo.file("src/lib.ts", "export function f(x) { return x; }\n");

    let sock_path = repo.path().join("hint.sock");
    let listener = UnixListener::bind(&sock_path).expect("bind unix socket");
    let server = spawn_hint_server(listener);
    let mut bridge = open_test_bridge(
        repo.path().to_path_buf(),
        "typescript",
        "typescript-language-server",
        &sock_path,
    );

    let src = "export function f(x) { return x; }\n";
    let fp = FileEditPlan::new(
        PathBuf::from("src/lib.ts"),
        src,
        vec![
            ByteEdit {
                start: 0,
                end: 6,
                replacement: "function a(p0: unknown) {}".to_owned(),
            },
            ByteEdit {
                start: 7,
                end: 15,
                replacement: "function b(p1: any) {}".to_owned(),
            },
        ],
    )
    .expect("file edit plan");
    let mut outcome = RefactorCliOutcome {
        applied: false,
        outcomes: Vec::new(),
        edit_plan: Some(EditPlan {
            id: "test".to_owned(),
            summary: "enrich".to_owned(),
            confidence: 0.9,
            files: vec![fp],
            evidence: None,
        }),
    };

    enrich_refactor_outcome(repo.path(), &mut bridge, &mut outcome);
    let edits = &outcome.edit_plan.expect("plan").files[0].edits;
    assert_eq!(edits[0].replacement, "function a(p0: string) {}");
    assert_eq!(edits[1].replacement, "function b(p1: number) {}");
    drop(bridge);
    let _ = server.join();
}

#[test]
fn lsp_type_oracle_unlocks_rust_extract() {
    let suite = Suite::new("cli-lsp-bridge-oracle");
    let repo = suite.scenario("repo");
    let src_a = indoc! {"
        pub fn run_a(items: &[i64]) -> i64 {
            let bonus = load_bonus();
            let mut total = 0;
            for &val in items {
                if val > 10 {
                    total += val + bonus;
                }
            }
            total + 1
        }
    "};
    let src_b = indoc! {"
        pub fn run_b(items: &[i64]) -> i64 {
            let bonus = load_bonus();
            let mut sum = 0;
            for &row in items {
                if row > 25 {
                    sum += row + bonus;
                }
            }
            sum + 2
        }
    "};
    repo.file("src/a.rs", src_a);
    repo.file("src/b.rs", src_b);

    let uri_a = format!("file://{}", repo.path().join("src/a.rs").display());
    let uri_b = format!("file://{}", repo.path().join("src/b.rs").display());
    let sock_path = repo.path().join("rust.sock");
    let listener = UnixListener::bind(&sock_path).expect("bind unix socket");
    let server = spawn_rust_oracle_and_rename_server(listener, uri_a, uri_b);
    let mut bridge = open_test_bridge(
        repo.path().to_path_buf(),
        "rust",
        "rust-analyzer",
        &sock_path,
    );

    let start_a = src_a.find("let mut total").expect("start a");
    let end_a = src_a.rfind("    total + 1").expect("end a");
    let start_b = src_b.find("let mut sum").expect("start b");
    let end_b = src_b.rfind("    sum + 2").expect("end b");
    let sites = vec![
        CloneSite {
            path: "src/a.rs".to_owned(),
            lang: Language::Rust,
            source: src_a.to_owned(),
            byte_start: start_a,
            byte_end: end_a,
            post_region_source: src_a[end_a..].to_owned(),
        },
        CloneSite {
            path: "src/b.rs".to_owned(),
            lang: Language::Rust,
            source: src_b.to_owned(),
            byte_start: start_b,
            byte_end: end_b,
            post_region_source: src_b[end_b..].to_owned(),
        },
    ];

    let syntax_only =
        plan_extract_refactor("sum_filtered", &sites, &[], &RefactorConfig::default())
            .expect("syntax-only");
    assert!(!syntax_only.applicable);

    let mut oracle = LspTypeOracle::new(&mut bridge);
    let with_lsp = plan_extract_refactor_with_oracle(
        "sum_filtered",
        &sites,
        &[],
        &RefactorConfig::default(),
        Some(&mut oracle),
    )
    .expect("with lsp oracle");
    assert!(with_lsp.applicable, "{}", with_lsp.message);

    drop(bridge);
    let _ = server.join();
}

#[test]
fn lsp_rename_decodes_and_applies_edits() {
    let suite = Suite::new("cli-lsp-bridge-rename");
    let repo = suite.scenario("repo");
    let src_a = indoc! {"
        pub fn run_a(items: &[i64]) -> i64 {
            items.len() as i64
        }
    "};
    let src_b = indoc! {"
        pub fn call_b(items: &[i64]) -> i64 {
            run_a(items)
        }
    "};
    repo.file("src/a.rs", src_a);
    repo.file("src/b.rs", src_b);

    let uri_a = format!("file://{}", repo.path().join("src/a.rs").display());
    let uri_b = format!("file://{}", repo.path().join("src/b.rs").display());
    let sock_path = repo.path().join("rust.sock");
    let listener = UnixListener::bind(&sock_path).expect("bind unix socket");
    let server = spawn_rust_oracle_and_rename_server(listener, uri_a, uri_b);
    let mut bridge = open_test_bridge(
        repo.path().to_path_buf(),
        "rust",
        "rust-analyzer",
        &sock_path,
    );

    let prepared = bridge
        .prepare_rename("rust", "src/a.rs", src_a, 7)
        .expect("prepare rename");
    assert_eq!(prepared.placeholder, "run_a");
    assert_eq!(
        (prepared.start_line, prepared.start_char, prepared.end_char),
        (0, 7, 12)
    );

    let (encoding, edits) = bridge
        .rename_symbol("rust", "src/a.rs", src_a, 7, "run_alpha")
        .expect("rename edits");
    assert_eq!(encoding, OffsetEncoding::Utf8);
    assert_eq!(edits.len(), 2);
    assert_eq!(edits[0].path, "src/a.rs");
    assert_eq!(edits[0].new_text, "run_alpha");
    assert_eq!(edits[1].path, "src/b.rs");
    assert_eq!(edits[1].new_text, "run_alpha");

    let rename_outcome =
        rename_symbol_edit_plan(repo.path(), &mut bridge, "src/a.rs", 7, "run_alpha")
            .expect("rename edit plan");
    assert_eq!(
        rename_outcome
            .prepared
            .as_ref()
            .map(|p| p.placeholder.as_str()),
        Some("run_a")
    );
    let rename_plan = rename_outcome.edit_plan.expect("rename plan");
    assert_eq!(rename_plan.files.len(), 2);
    let renamed_a = rename_plan.files[0].apply_to_str(src_a).expect("apply a");
    assert!(renamed_a.starts_with("pub fn run_alpha("));

    drop(bridge);
    let _ = server.join();
}

#[test]
fn rename_symbol_edit_plan_enforces_containment_and_propagates_read_errors() {
    let suite = Suite::new("cli-lsp-bridge-rename-guards");
    let repo = suite.scenario("repo");
    let src_a = "pub fn run_a() {}\n";
    repo.file("src/a.rs", src_a);
    repo.file("README.txt", "plain notes\n");

    let sock_path = repo.path().join("guard.sock");
    let listener = UnixListener::bind(&sock_path).expect("bind unix socket");
    let outside_uri = "file:///tmp/outside_kiban_rename_target.rs".to_owned();
    let missing_uri = format!("file://{}", repo.path().join("src/missing.rs").display());
    let server = spawn_rust_oracle_and_rename_server(listener, outside_uri, missing_uri);
    let mut bridge = open_test_bridge(
        repo.path().to_path_buf(),
        "rust",
        "rust-analyzer",
        &sock_path,
    );

    let unsupported = rename_symbol_edit_plan(repo.path(), &mut bridge, "README.txt", 0, "x")
        .expect("unsupported language returns outcome");
    assert!(unsupported.edit_plan.is_none());
    assert_eq!(
        unsupported.evidence,
        vec!["unsupported language for README.txt".to_owned()]
    );

    assert_eq!(
        resolve_contained_file(repo.path(), "../outside.rs")
            .expect_err("reject ..")
            .to_string(),
        "path `../outside.rs` must reside inside the repository"
    );
    assert_eq!(
        resolve_contained_file(repo.path(), "/etc/hosts")
            .expect_err("reject abs")
            .to_string(),
        "path `/etc/hosts` must reside inside the repository"
    );
    validate_contained_target_path(repo.path(), "src/nested/new.rs").expect("allow nested target");
    assert_eq!(
        validate_contained_target_path(repo.path(), "../escape.rs")
            .expect_err("reject escaping target")
            .to_string(),
        "path `../escape.rs` must reside inside the repository"
    );
    symlink(
        "/tmp/nonexistent_kiban_external_target.rs",
        repo.path().join("src/dangling.rs"),
    )
    .expect("create dangling symlink");
    assert_eq!(
        validate_contained_target_path(repo.path(), "src/dangling.rs")
            .expect_err("reject dangling symlink target")
            .to_string(),
        "path `src/dangling.rs` must reside inside the repository"
    );

    let err = rename_symbol_edit_plan(repo.path(), &mut bridge, "src/a.rs", 7, "run_b")
        .expect_err("external edit URI outside repo must error");
    assert_eq!(
        err.to_string(),
        "path `/tmp/outside_kiban_rename_target.rs` must reside inside the repository"
    );

    drop(bridge);
    let _ = server.join();
}

#[test]
fn rename_symbol_edit_plan_errors_on_missing_referenced_peer_file() {
    let suite = Suite::new("cli-lsp-bridge-rename-missing-peer");
    let repo = suite.scenario("repo");
    repo.file("src/a.rs", "pub fn run_a() {}\n");

    let sock_path = repo.path().join("missing.sock");
    let listener = UnixListener::bind(&sock_path).expect("bind unix socket");
    let uri_a = format!("file://{}", repo.path().join("src/a.rs").display());
    let missing_uri = format!("file://{}", repo.path().join("src/ghost.rs").display());
    let server = spawn_rust_oracle_and_rename_server(listener, uri_a, missing_uri);
    let mut bridge = open_test_bridge(
        repo.path().to_path_buf(),
        "rust",
        "rust-analyzer",
        &sock_path,
    );

    let err = rename_symbol_edit_plan(repo.path(), &mut bridge, "src/a.rs", 7, "run_b")
        .expect_err("unreadable peer file must propagate error");
    assert!(err.to_string().contains("src/ghost.rs"));

    drop(bridge);
    let _ = server.join();
}
