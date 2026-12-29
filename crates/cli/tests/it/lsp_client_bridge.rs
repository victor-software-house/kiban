#[cfg(unix)]
use std::fs::{self, Permissions};
#[cfg(unix)]
use std::io::BufReader;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt as _;
#[cfg(unix)]
use std::os::unix::net::UnixListener;
use std::process::ExitCode;
#[cfg(unix)]
use std::thread;

use indoc::indoc;
#[cfg(unix)]
use kiban_lsp_client::transport::{read_framed_json, write_framed_json};
use serde_json::{Value, json};

use crate::common::{Suite, run_kiban_bin};

#[cfg(unix)]
#[test]
fn check_attaches_to_warm_unix_socket_and_never_cold_spawns_by_default() {
    let suite = Suite::new("s8-warm-socket").expect("suite");
    let repo = suite.scenario("repo").expect("scenario");

    let sock_path = repo.path().join("mock-ra.sock");
    let listener = UnixListener::bind(&sock_path).expect("bind unix socket");
    let server = thread::spawn(move || {
        let Ok((stream, _)) = listener.accept() else {
            return;
        };
        let mut reader = BufReader::new(stream.try_clone().expect("clone"));
        let mut writer = stream;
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
                "textDocument/diagnostic" => json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": {
                        "kind": "full",
                        "items": [{
                            "severity": 2,
                            "code": "S8SOCK",
                            "message": "warm socket diagnostic hit",
                            "range": {
                                "start": { "line": 0, "character": 0 },
                                "end": { "line": 0, "character": 2 }
                            }
                        }]
                    }
                }),
                _ => json!({ "jsonrpc": "2.0", "id": id, "result": null }),
            };
            let _ = write_framed_json(&mut writer, &resp);
        }
    });

    let sock_uri = format!("unix://{}", sock_path.display());
    repo.file(
        "kiban.luau",
        format!(
            indoc! {r#"
                use {{ "@std/rust" }}
                repo {{ default_branch = "main" }}
                configure "lsp_clients" {{
                    servers = {{
                        ["rust-analyzer"] = {{
                            socket = "{sock_uri}",
                        }},
                    }},
                }}
            "#},
            sock_uri = sock_uri
        ),
    )
    .expect("kiban.luau");
    repo.file("src/lib.rs", "pub fn clean() -> i32 { 1 }\n")
        .expect("src/lib.rs");

    let dir_str = repo.path().display().to_string();
    let (code, stdout, stderr) =
        run_kiban_bin(&["check", "--dir", &dir_str, "--json", "--no-cache"]);
    assert_eq!(code, ExitCode::SUCCESS, "warn exits 0; err={stderr}");
    let parsed: Value = serde_json::from_str(&stdout).expect("check json");
    let has_socket_diag = parsed["diagnostics"]
        .as_array()
        .expect("diagnostics")
        .iter()
        .any(|d| d["rule_id"] == "lsp/rust-analyzer/S8SOCK");
    assert!(
        has_socket_diag,
        "warm socket diagnostic must surface on default kiban check: {parsed}"
    );
    let _ = server.join();
}

#[cfg(unix)]
#[test]
fn manual_cli_arch_with_lsp_runs_without_trust_and_updates_reachability() {
    let suite = Suite::new("s8-stdio-bridge").expect("suite");
    let mock_dir = suite.scenario("mock-lsp").expect("mock dir");
    mock_dir
        .copy_fixture_dir("lsp-bridge")
        .expect("copy mock-lsp fixture");
    let mock_script = mock_dir.path().join("mock-lsp.py");
    fs::set_permissions(&mock_script, Permissions::from_mode(0o755)).expect("chmod");
    let repo = suite.scenario("repo").expect("scenario");

    let script_path = mock_script.display().to_string();
    repo.file(
        "kiban.luau",
        format!(
            indoc! {r#"
                use {{ "@std/rust" }}
                repo {{ default_branch = "main" }}
                configure "intent_drift" {{ enabled = false }}
                configure "reachability" {{ min_confidence = 50 }}
                configure "lsp_clients" {{
                    servers = {{
                        ["rust-analyzer"] = {{
                            binary = {{ path = "{script_path}" }},
                        }},
                    }},
                }}
            "#},
            script_path = script_path
        ),
    )
    .expect("kiban.luau");
    repo.file(
        "src/lib.rs",
        indoc! {"
            mod helpers;
            pub fn entry() { helpers::live(); }
        "},
    )
    .expect("src/lib.rs");
    repo.file(
        "src/helpers.rs",
        indoc! {r#"
            pub fn live() {}
            #[cfg(feature = "extra")]
            fn gated_dead() {}
        "#},
    )
    .expect("src/helpers.rs");

    let dir_str = repo.path().display().to_string();
    let (code, stdout, stderr) = run_kiban_bin(&["arch", "--dir", &dir_str, "--lsp", "--explain"]);
    assert_eq!(code, ExitCode::SUCCESS, "arch --lsp exits 0; err={stderr}");
    insta::assert_snapshot!("lsp_bridge_arch_explain", stdout);

    let (off_code, _, off_err) = run_kiban_bin(&["arch", "--dir", &dir_str, "--no-lsp"]);
    assert_eq!(
        off_code,
        ExitCode::SUCCESS,
        "arch --no-lsp exits 0; err={off_err}"
    );
}

#[cfg(unix)]
#[test]
fn refactor_with_lsp_enriches_clone_parameter_types() {
    let suite = Suite::new("s8-refactor-lsp").expect("suite");
    let mock_dir = suite.scenario("mock-lsp").expect("mock dir");
    mock_dir
        .copy_fixture_dir("lsp-bridge")
        .expect("copy mock-lsp fixture");
    let mock_script = mock_dir.path().join("mock-lsp.py");
    fs::set_permissions(&mock_script, Permissions::from_mode(0o755)).expect("chmod");
    let repo = suite.scenario("repo").expect("scenario");

    let script_path = mock_script.display().to_string();
    repo.file(
        "kiban.luau",
        format!(
            indoc! {r#"
                use {{ "@std/rust" }}
                repo {{ default_branch = "main" }}
                configure "duplicates" {{ warn_tokens = 12, warn_lines = 3 }}
                configure "lsp_clients" {{
                    servers = {{
                        ["rust-analyzer"] = {{
                            binary = {{ path = "{script_path}" }},
                        }},
                    }},
                }}
            "#},
            script_path = script_path
        ),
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
    .expect("src/a.rs");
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
    .expect("src/b.rs");

    let dir_str = repo.path().display().to_string();
    let (code, stdout, stderr) = run_kiban_bin(&[
        "refactor",
        "--dir",
        &dir_str,
        "--lsp",
        "--helper-name",
        "shared_check",
        "--roi-multiplier",
        "1.0",
        "--json",
    ]);
    assert_eq!(
        code,
        ExitCode::SUCCESS,
        "refactor --lsp exits 0; err={stderr}"
    );
    let parsed: Value = serde_json::from_str(&stdout).expect("refactor json");
    assert_eq!(parsed["applied"], Value::Bool(false));
    let has_edit_plan = !parsed["edit_plan"].is_null();
    assert!(
        has_edit_plan,
        "expected refactor edit_plan with LSP enrichment: {parsed}"
    );
}
