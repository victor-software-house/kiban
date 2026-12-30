use std::{
    io::{BufRead as _, Cursor},
    path::PathBuf,
};

use ctl_core::fixture::Suite;
use rstest::rstest;
use serde_json::{Value, json};

use super::{BridgeScope, DefaultDirReader, REJECTED_CONFINED_DIR};

#[rstest]
#[case::injects_dir_when_missing(
    r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"kiban_symbols","arguments":{"query":"foo"}}}"#,
    Some("/repo/a")
)]
#[case::creates_arguments_when_omitted(
    r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"kiban_map"}}"#,
    Some("/repo/a")
)]
#[case::preserves_explicit_dir(
    r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"kiban_map","arguments":{"dir":"/explicit"}}}"#,
    Some("/explicit")
)]
#[case::resolves_relative_dir_against_default_root(
    r#"{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"kiban_map","arguments":{"dir":"crates/core"}}}"#,
    Some("/repo/a/crates/core")
)]
#[case::ignores_non_tool_call(r#"{"jsonrpc":"2.0","id":4,"method":"ping","params":{}}"#, None)]
fn default_dir_reader_rewrites_only_omitted_tool_call_dirs(
    #[case] input_line: &str,
    #[case] expected_dir: Option<&str>,
) {
    let payload = format!("{input_line}\n");
    let mut reader = DefaultDirReader::new(
        Cursor::new(payload),
        BridgeScope::DefaultDir(PathBuf::from("/repo/a")),
        64 * 1024,
    );
    let mut line = String::new();
    let n = reader.read_line(&mut line).expect("read line");
    assert!(n > 0);
    let parsed: Value = serde_json::from_str(line.trim()).expect("valid json");
    let actual_dir = parsed
        .get("params")
        .and_then(|p| p.get("arguments"))
        .and_then(|a| a.get("dir"))
        .and_then(Value::as_str);
    assert_eq!(actual_dir, expected_dir);
}

#[rstest]
#[case::allows_relative_subdir("sub", true)]
#[case::blocks_parent_traversal("../other", false)]
#[case::blocks_sibling_absolute("@other", false)]
fn confined_bridge_reader_allows_subtrees_and_blocks_escapes(
    #[case] requested_dir: &str,
    #[case] expect_allowed: bool,
) {
    let suite = Suite::new("bridge-confined");
    let repo = suite.scenario("repo");
    let _ = repo.file("sub/lib.rs", "pub fn x() {}\n");
    let other = suite.scenario("other");
    let canonical_repo = repo.path().canonicalize().expect("canonical repo");
    let canonical_sub = repo.path().join("sub").canonicalize().expect("sub");
    let dir_arg = if requested_dir == "@other" {
        other.path().display().to_string()
    } else {
        requested_dir.to_owned()
    };
    let expected = if expect_allowed {
        canonical_sub.display().to_string()
    } else {
        REJECTED_CONFINED_DIR.to_owned()
    };

    let msg = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/call",
        "params": { "name": "kiban_map", "arguments": { "dir": dir_arg } }
    });
    let payload = format!("{msg}\n");
    let mut reader = DefaultDirReader::new(
        Cursor::new(payload),
        BridgeScope::Confined(canonical_repo),
        64 * 1024,
    );
    let mut line = String::new();
    let _ = reader.read_line(&mut line).expect("read");
    let parsed: Value = serde_json::from_str(line.trim()).expect("json");
    assert_eq!(
        parsed["params"]["arguments"]["dir"].as_str(),
        Some(expected.as_str())
    );
}

#[rstest]
#[case::null_arguments(json!(null))]
#[case::scalar_arguments(json!(42))]
#[case::array_arguments(json!(["bad"]))]
fn confined_bridge_replaces_non_object_arguments_with_confined_root(#[case] raw_args: Value) {
    let suite = Suite::new("bridge-non-object-args");
    let repo = suite.scenario("repo");
    let canonical_repo = repo.path().canonicalize().expect("canonical repo");
    let msg = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/call",
        "params": { "name": "kiban_map", "arguments": raw_args }
    });
    let payload = format!("{msg}\n");
    let mut reader = DefaultDirReader::new(
        Cursor::new(payload),
        BridgeScope::Confined(canonical_repo.clone()),
        64 * 1024,
    );
    let mut line = String::new();
    let _ = reader.read_line(&mut line).expect("read");
    let parsed: Value = serde_json::from_str(line.trim()).expect("json");
    assert_eq!(
        parsed["params"]["arguments"]["dir"].as_str(),
        Some(canonical_repo.display().to_string().as_str())
    );
}

#[test]
fn default_dir_reader_passes_invalid_json_and_oversized_lines_unchanged() {
    let raw = "not-json\n";
    let mut reader = DefaultDirReader::new(
        Cursor::new(raw),
        BridgeScope::DefaultDir(PathBuf::from("/repo/a")),
        64 * 1024,
    );
    let mut out = String::new();
    let _ = reader.read_line(&mut out).expect("read raw");
    assert_eq!(out, raw);

    let msg = json!({
        "jsonrpc": "2.0",
        "id": 9,
        "method": "tools/call",
        "params": { "name": "kiban_map", "arguments": {} }
    })
    .to_string();
    let oversized = format!("{msg}\n");
    let mut tiny = DefaultDirReader::new(
        Cursor::new(oversized.clone()),
        BridgeScope::DefaultDir(PathBuf::from("/repo/a")),
        16,
    );
    let mut unchanged = String::new();
    let _ = tiny.read_line(&mut unchanged).expect("read oversized");
    assert_eq!(unchanged, oversized);
}

#[test]
fn daemon_accepts_root_distinguishes_confined_and_shared_daemons() {
    use std::{
        path::Path,
        thread,
        time::{Duration, Instant},
    };

    use kiban_core::daemon_os::Shutdown;

    use super::{daemon_accepts_root, is_daemon_socket_live};
    use crate::commands::mcp::{
        McpConfig, SymbolicMcpServer,
        daemon::{McpDaemonConfig, ServeMode, serve_daemon},
    };

    fn with_live_daemon(srv: SymbolicMcpServer, sock: &Path, check: impl FnOnce(&McpDaemonConfig)) {
        let cfg = McpDaemonConfig::builder()
            .socket_path(sock.to_path_buf())
            .build();
        let shutdown = Shutdown::new();
        let stop = shutdown.clone();
        let srv_cfg = cfg.clone();
        let handle = thread::spawn(move || serve_daemon(srv, &srv_cfg, ServeMode::Managed, &stop));
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline && !is_daemon_socket_live(sock) {
            thread::sleep(Duration::from_millis(10));
        }
        check(&cfg);
        shutdown.request();
        handle.join().expect("join").expect("clean shutdown");
    }

    let suite = Suite::new("bridge-daemon-scope");
    let repo = suite.scenario("repo");
    let other = suite.scenario("other");
    let _ = repo.file("sub/lib.rs", "pub fn x() {}\n");
    let sock_dir = suite.scenario("sock");
    let confined_sock = sock_dir.path().join("confined.sock");
    let missing_cfg = McpDaemonConfig::builder()
        .socket_path(confined_sock.clone())
        .build();
    assert!(!daemon_accepts_root(&missing_cfg, repo.path()));

    let confined_srv = SymbolicMcpServer::new(repo.path().to_path_buf(), McpConfig::default());
    with_live_daemon(confined_srv, &confined_sock, |cfg| {
        assert!(daemon_accepts_root(cfg, repo.path()));
        assert!(daemon_accepts_root(cfg, &repo.path().join("sub")));
        assert!(!daemon_accepts_root(cfg, other.path()));
    });

    let shared_sock = sock_dir.path().join("shared.sock");
    let shared_srv = SymbolicMcpServer::new_daemon(repo.path().to_path_buf(), McpConfig::default());
    with_live_daemon(shared_srv, &shared_sock, |cfg| {
        assert!(daemon_accepts_root(cfg, other.path()));
    });
}
