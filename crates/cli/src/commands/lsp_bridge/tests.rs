use std::{
    io::BufReader,
    os::unix::net::UnixListener,
    path::PathBuf,
    thread::{self, JoinHandle},
};

use ctl_core::fixture::Suite;
use indoc::indoc;
use kiban_core::{
    plan::{ByteEdit, EditPlan, FileEditPlan},
    trust::TrustLevel,
};
use kiban_lsp_client::{
    CliLspOverride, ExecutionSurface, LspBridge, LspBridgeConfig, ServerOverlay,
    transport::{read_framed_json, write_framed_json},
};
use serde_json::{Value, json};

use super::enrich_refactor_outcome;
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

#[test]
fn enrich_refactor_replaces_placeholders_from_hover_and_inlay_hint() {
    let suite = Suite::new("cli-lsp-bridge-enrich");
    let repo = suite.scenario("repo");
    repo.file("src/lib.ts", "export function f(x) { return x; }\n");

    let sock_path = repo.path().join("hint.sock");
    let listener = UnixListener::bind(&sock_path).expect("bind unix socket");
    let server = spawn_hint_server(listener);

    let mut cfg = LspBridgeConfig::default();
    cfg.language_servers.insert(
        "typescript".to_owned(),
        vec!["typescript-language-server".to_owned()],
    );
    cfg.servers.insert(
        "typescript-language-server".to_owned(),
        ServerOverlay {
            socket: Some(format!("unix://{}", sock_path.display())),
            ..ServerOverlay::default()
        },
    );
    let mut bridge = LspBridge::new(
        repo.path().to_path_buf(),
        cfg,
        ExecutionSurface::CliRefactor,
        CliLspOverride::ForceAuto,
        TrustLevel::Trusted,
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
