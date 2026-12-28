mod unit;

#[cfg(unix)]
use std::os::unix::net::UnixListener;
use std::{
    io::{BufReader, Cursor},
    net::TcpListener,
    thread,
    time::Duration,
};

use ctl_core::fixture::Suite;
use indoc::indoc;
use kiban_core::trust::TrustLevel;
use serde_json::{Value, json};

use super::{LspConnection, read_framed_json, write_framed_json};
use crate::{
    LspBridge,
    config::{
        CliLspOverride, ExecutionSurface, FeatureMaskOverlay, LspBridgeConfig, ServerOverlay,
        ServerSpec,
    },
    encoding::OffsetEncoding,
    has_root_marker,
    queries::CallDirection,
};

#[test]
fn framing_round_trips_content_length_messages() {
    let msg = json!({"jsonrpc": "2.0", "id": 1, "method": "initialize"});
    let mut wire = Vec::new();
    write_framed_json(&mut wire, &msg).expect("write frame");
    let mut reader = BufReader::new(Cursor::new(wire));
    let decoded = read_framed_json(&mut reader).expect("read frame");
    assert_eq!(decoded, Some(msg));
}

#[test]
fn tcp_transport_blocks_remote_hosts_unless_opted_in() {
    let suite = Suite::new("lsp-tcp-block");
    let repo = suite.scenario("repo");
    let spec = ServerSpec::new("remote", &["rust"], "remote", &[], &[]);
    let err = LspConnection::connect_socket(&spec, "tcp://192.0.2.1:9999", repo.path())
        .expect_err("remote tcp must be blocked by default");
    assert!(
        err.to_string().contains("non-loopback"),
        "expected non-loopback rejection, got: {err}"
    );
}

#[cfg(unix)]
fn mock_lsp_response(method: &str, id: u64) -> Value {
    match method {
        "initialize" => json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": { "capabilities": { "positionEncoding": "utf-8" } }
        }),
        "textDocument/hover" => json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": {
                "contents": {
                    "kind": "markdown",
                    "value": indoc! {"
                        ```rust
                        &str
                        ```
                    "}
                }
            }
        }),
        "textDocument/inlayHint" => json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": [{ "position": { "line": 0, "character": 10 }, "label": ": usize" }]
        }),
        "textDocument/semanticTokens/full" => json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": { "data": [0, 3, 4, 12, 1, 1, 2, 5, 8, 0] }
        }),
        "textDocument/definition" => json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": [{
                "uri": "file:///workspace/src/lib.rs",
                "range": {
                    "start": { "line": 4, "character": 0 },
                    "end": { "line": 4, "character": 6 }
                }
            }]
        }),
        "textDocument/references" => json!({ "jsonrpc": "2.0", "id": id, "result": [] }),
        "textDocument/prepareCallHierarchy" => json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": [{ "name": "target", "uri": "file:///workspace/src/lib.rs" }]
        }),
        "callHierarchy/incomingCalls" => json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": [{
                "from": {
                    "name": "caller_fn",
                    "uri": "file:///workspace/src/main.rs",
                    "range": {
                        "start": { "line": 10, "character": 0 },
                        "end": { "line": 10, "character": 9 }
                    }
                }
            }]
        }),
        "textDocument/diagnostic" => json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": {
                "kind": "full",
                "items": [{
                    "severity": 1,
                    "code": "E0308",
                    "message": "mismatched types",
                    "range": {
                        "start": { "line": 0, "character": 0 },
                        "end": { "line": 0, "character": 2 }
                    }
                }]
            }
        }),
        _ => json!({ "jsonrpc": "2.0", "id": id, "result": null }),
    }
}

#[cfg(unix)]
#[test]
fn warm_unix_socket_handles_all_candidate_queries_and_timeouts() {
    let suite = Suite::new("lsp-unix-mock");
    let repo = suite.scenario("repo");
    let sock_path = repo.path().join("mock-lsp.sock");
    let listener = UnixListener::bind(&sock_path).expect("bind unix socket");

    let server_thread = thread::spawn(move || {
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
            // Send a server request with the same `id` so the client skips it.
            if method == "textDocument/hover" {
                let _ = write_framed_json(
                    &mut writer,
                    &json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "method": "workspace/configuration",
                        "params": { "items": [] }
                    }),
                );
            }
            let _ = write_framed_json(&mut writer, &mock_lsp_response(method, id));
        }
    });

    let mut cfg = LspBridgeConfig::default();
    cfg.servers.insert(
        "rust-analyzer".to_owned(),
        ServerOverlay {
            socket: Some(format!("unix://{}", sock_path.display())),
            ..ServerOverlay::default()
        },
    );

    let mut bridge = LspBridge::new(
        repo.path().to_path_buf(),
        cfg,
        ExecutionSurface::CliCheck,
        CliLspOverride::Inherit,
        TrustLevel::Untrusted,
    );
    let src = "fn demo(x: &str) {}\n";
    let hover = bridge
        .hover_signature("rust", "src/lib.rs", src, 8)
        .expect("hover signature");
    assert_eq!(hover.text, "&str");
    assert_eq!(bridge.inlay_hints("rust", "src/lib.rs", src, 0, 1).len(), 1);
    assert_eq!(bridge.semantic_tokens("rust", "src/lib.rs", src).len(), 2);
    assert_eq!(bridge.definitions("rust", "src/lib.rs", src, 3).len(), 1);
    assert_eq!(
        bridge.references("rust", "src/lib.rs", src, 3),
        Some(Vec::new())
    );
    let callers = bridge
        .call_hierarchy("rust", "src/lib.rs", src, 3, CallDirection::Incoming)
        .expect("call hierarchy");
    assert_eq!(callers.len(), 1);
    assert_eq!(callers[0].name, "caller_fn");
    let diags = bridge.pull_diagnostics("rust", "src/lib.rs", src);
    assert_eq!(diags.len(), 1);
    assert_eq!(diags[0].rule_id, "lsp/rust-analyzer/E0308");
    drop(bridge);
    let _ = server_thread.join();
}

#[test]
fn loopback_tcp_timeout_degrades_gracefully_with_evidence_note() {
    let suite = Suite::new("lsp-tcp-timeout");
    let repo = suite.scenario("repo");
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let addr = listener.local_addr().expect("local addr");

    let server_thread = thread::spawn(move || {
        let Ok((stream, _)) = listener.accept() else {
            return;
        };
        let mut reader = BufReader::new(stream.try_clone().expect("clone"));
        let mut writer = stream;
        if let Ok(Some(msg)) = read_framed_json(&mut reader) {
            let id = msg.get("id").and_then(Value::as_u64).unwrap_or(1);
            let _ = write_framed_json(
                &mut writer,
                &json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": { "capabilities": { "positionEncoding": "utf-16" } }
                }),
            );
        }
        thread::sleep(Duration::from_millis(400));
    });

    let mut cfg = LspBridgeConfig::default();
    cfg.servers.insert(
        "rust-analyzer".to_owned(),
        ServerOverlay {
            socket: Some(format!("tcp://{addr}")),
            request_timeout_ms: Some(80),
            offset_encoding: Some(OffsetEncoding::Utf16),
            ..ServerOverlay::default()
        },
    );

    let mut bridge = LspBridge::new(
        repo.path().to_path_buf(),
        cfg,
        ExecutionSurface::CliCheck,
        CliLspOverride::Inherit,
        TrustLevel::Untrusted,
    );
    let res = bridge.references("rust", "src/lib.rs", "fn dead() {}\n", 3);
    assert!(res.is_none(), "timeout must degrade to None");
    assert!(
        bridge
            .evidence_notes()
            .iter()
            .any(|n| n.reason.contains("timed out")),
        "evidence notes must record timeout: {:?}",
        bridge.evidence_notes()
    );
    drop(bridge);
    let _ = server_thread.join();
}

#[test]
fn untrusted_lsp_server_blocks_stdio_and_records_evidence() {
    let suite = Suite::new("lsp-untrusted-block");
    let repo = suite.scenario("repo");
    let spec = ServerSpec::new("rust-analyzer", &["rust"], "rust-analyzer", &[], &[]);
    assert!(has_root_marker(&spec, repo.path()));

    let mut cfg = LspBridgeConfig::default();
    cfg.servers.insert(
        "rust-analyzer".to_owned(),
        ServerOverlay {
            socket: Some(format!(
                "unix://{}",
                repo.path().join("missing.sock").display()
            )),
            ..ServerOverlay::default()
        },
    );
    let mut bridge = LspBridge::new(
        repo.path().to_path_buf(),
        cfg,
        ExecutionSurface::LspServer,
        CliLspOverride::Inherit,
        TrustLevel::Untrusted,
    );
    assert_ne!(format!("{bridge:?}"), "");
    assert!(!bridge.is_connected("rust"));
    assert_eq!(
        bridge
            .pull_diagnostics("rust", "src/lib.rs", "fn a() {}\n")
            .len(),
        0
    );
    assert!(
        bridge
            .evidence_notes()
            .iter()
            .any(|n| n.reason.contains("untrusted")),
        "expected untrusted spawn refusal note: {:?}",
        bridge.evidence_notes()
    );
}

#[cfg(unix)]
fn assert_all_queries_empty(bridge: &mut LspBridge) {
    let src = "fn demo() {}\n";
    assert!(
        bridge
            .hover_signature("rust", "src/lib.rs", src, 3)
            .is_none()
    );
    assert_eq!(bridge.inlay_hints("rust", "src/lib.rs", src, 0, 1).len(), 0);
    assert_eq!(bridge.semantic_tokens("rust", "src/lib.rs", src).len(), 0);
    assert_eq!(bridge.definitions("rust", "src/lib.rs", src, 3).len(), 0);
    assert!(bridge.references("rust", "src/lib.rs", src, 3).is_none());
    assert!(
        bridge
            .call_hierarchy("rust", "src/lib.rs", src, 3, CallDirection::Outgoing)
            .is_none()
    );
    assert_eq!(bridge.pull_diagnostics("rust", "src/lib.rs", src).len(), 0);
}

#[cfg(unix)]
#[test]
fn disabled_features_and_jsonrpc_errors_degrade_cleanly_across_all_queries() {
    let suite = Suite::new("lsp-error-degrade");
    let repo = suite.scenario("repo");
    let sock_path = repo.path().join("err-lsp.sock");
    let listener = UnixListener::bind(&sock_path).expect("bind unix socket");

    let server_thread = thread::spawn(move || {
        for _ in 0..2 {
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
                let resp = if method == "initialize" {
                    json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": { "capabilities": { "positionEncoding": "utf-8" } }
                    })
                } else {
                    json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "error": { "code": -32601, "message": "method unsupported" }
                    })
                };
                let _ = write_framed_json(&mut writer, &resp);
            }
        }
    });

    let mut disabled_cfg = LspBridgeConfig::default();
    disabled_cfg.servers.insert(
        "rust-analyzer".to_owned(),
        ServerOverlay {
            socket: Some(format!("unix://{}", sock_path.display())),
            features: Some(FeatureMaskOverlay {
                type_queries: Some(false),
                references: Some(false),
                call_hierarchy: Some(false),
                semantic_tokens: Some(false),
                diagnostics: Some(false),
            }),
            ..ServerOverlay::default()
        },
    );
    let mut disabled = LspBridge::new(
        repo.path().to_path_buf(),
        disabled_cfg,
        ExecutionSurface::CliCheck,
        CliLspOverride::Inherit,
        TrustLevel::Trusted,
    );
    assert_all_queries_empty(&mut disabled);
    assert!(disabled.is_connected("rust"));
    drop(disabled);

    let mut err_cfg = LspBridgeConfig::default();
    err_cfg.servers.insert(
        "rust-analyzer".to_owned(),
        ServerOverlay {
            socket: Some(format!("unix://{}", sock_path.display())),
            ..ServerOverlay::default()
        },
    );
    let mut degraded = LspBridge::new(
        repo.path().to_path_buf(),
        err_cfg,
        ExecutionSurface::CliCheck,
        CliLspOverride::Inherit,
        TrustLevel::Trusted,
    );
    assert_all_queries_empty(&mut degraded);
    assert!(degraded.evidence_notes().len() >= 7);
    drop(degraded);
    let _ = server_thread.join();
}
