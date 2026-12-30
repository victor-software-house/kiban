//! Tests for warm MCP caches, memory trims, and the Unix socket daemon.

use std::{io::Write as _, path::PathBuf, process::Stdio};

use ctl_core::view::Present as _;
use indoc::indoc;
use kiban::{McpConfig, McpServiceOutcome, PressureAction, ServiceMechanism, SymbolicMcpServer};
use serde_json::{Value, json};

use crate::common::{Suite, kiban_cmd};

#[test]
fn mcp_warm_preflight_snippets_and_memory_pressure_reclamation() {
    let suite = Suite::new("mcp-warm-cache").expect("suite");
    let repo = suite.scenario("repo").expect("scenario");
    repo.file(
        "kiban.luau",
        indoc! {r#"
            use { "@std/rust" }
            configure "duplicates" { warn_tokens = 12, warn_lines = 3 }
        "#},
    )
    .expect("kiban.luau");
    repo.file(
        "src/billing.rs",
        indoc! {r#"
            pub fn check_billing(raw: &str) {
                let trimmed = raw.trim();
                if trimmed.is_empty() {
                    log_error("billing");
                }
            }
        "#},
    )
    .expect("billing.rs");

    let srv = SymbolicMcpServer::new(repo.path().to_path_buf(), McpConfig::default());

    let preflight = srv
        .handle_message(&json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": {
                "name": "kiban_preflight",
                "arguments": {
                    "target": "src/auth.rs",
                    "name": "check_auth",
                    "snippet": indoc! {r#"
                        pub fn check_auth(raw: &str) {
                            let cleaned = raw.trim();
                            if cleaned.is_empty() {
                                log_error("auth");
                            }
                        }
                    "#}
                }
            }
        }))
        .expect("preflight reply");
    assert_eq!(preflight["result"]["isError"].as_bool(), Some(false));
    let clones = preflight["result"]["structuredContent"]["report"]["snippet_clones"]
        .as_array()
        .expect("snippet_clones array");
    assert!(
        clones
            .iter()
            .any(|item| item["path"].as_str() == Some("src/billing.rs")),
        "warm fragment cache must report clone match against src/billing.rs: {preflight}"
    );

    let arch = srv
        .handle_message(&json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": {
                "name": "kiban_architecture",
                "arguments": { "dsm": true }
            }
        }))
        .expect("arch reply");
    assert_eq!(arch["result"]["isError"].as_bool(), Some(false));
    assert_eq!(srv.cache_stats().cached_graphs, 1);

    let warn_stats = srv.reclaim_caches(PressureAction::Warn);
    assert_eq!(warn_stats.cached_graphs, 0);
    assert_eq!(warn_stats.fragment_files, 0);
    assert_eq!(warn_stats.workspaces, 1);

    let crit_stats = srv.reclaim_caches(PressureAction::Critical);
    assert_eq!(crit_stats.workspaces, 0);
}

#[test]
fn mcp_no_daemon_runs_direct_stdio_and_service_outcome_presents_fields() {
    let suite = Suite::new("mcp-no-daemon").expect("suite");
    let repo = suite.scenario("repo").expect("scenario");
    repo.file("src/lib.rs", "pub fn alpha() -> i32 { 1 }\n")
        .expect("lib.rs");
    let dir_str = repo.path().display().to_string();

    let mut child = kiban_cmd()
        .env("KIBAN_SOCKET", "/tmp/unused-kiban-daemon.sock")
        .env("KIBAN_IDLE_TIMEOUT", "30")
        .args(["mcp", "--no-daemon", "--dir", &dir_str])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn kiban mcp --no-daemon");
    {
        let mut stdin = child.stdin.take().expect("stdin");
        let payload = indoc! {r#"
            {"jsonrpc":"2.0","id":1,"method":"ping","params":{}}
        "#};
        stdin.write_all(payload.as_bytes()).expect("write stdin");
    }
    let output = child.wait_with_output().expect("wait mcp");
    assert!(output.status.success());
    let reply: Value = serde_json::from_str(String::from_utf8(output.stdout).expect("utf8").trim())
        .expect("json reply");
    assert_eq!(reply["id"].as_i64(), Some(1));

    let installed = McpServiceOutcome::Installed {
        label: "kiban-mcp-v1".to_owned(),
        socket_path: PathBuf::from("/tmp/kiban-mcp.sock"),
        socket_name: "mcp".to_owned(),
        mechanism: ServiceMechanism::SystemdUser,
        status: "installed".to_owned(),
    };
    let uninstalled = McpServiceOutcome::Uninstalled {
        label: "kiban-mcp-v1".to_owned(),
        socket_path: PathBuf::from("/tmp/kiban-mcp.sock"),
        mechanism: ServiceMechanism::LaunchAgent,
    };
    let installed_json = serde_json::to_value(&installed).expect("serialize installed");
    assert_eq!(installed_json["action"].as_str(), Some("installed"));
    assert_eq!(installed_json["mechanism"].as_str(), Some("systemd-user"));
    let uninstalled_json = serde_json::to_value(&uninstalled).expect("serialize uninstalled");
    assert_eq!(uninstalled_json["action"].as_str(), Some("uninstalled"));
    assert_eq!(uninstalled_json["mechanism"].as_str(), Some("launchd"));
    assert_ne!(format!("{:?}", installed.present()), "");
    assert_ne!(format!("{:?}", uninstalled.present()), "");
}

#[cfg(not(feature = "mcp-daemon"))]
#[test]
fn mcp_daemon_flag_returns_clear_feature_error_when_disabled() {
    use std::process::ExitCode;

    use crate::common::run_kiban_bin;

    let (code, _stdout, stderr) = run_kiban_bin(&["mcp", "--daemon"]);
    assert_ne!(code, ExitCode::SUCCESS);
    assert!(
        stderr.contains("mcp-daemon"),
        "expected feature hint in stderr: {stderr}"
    );
}

#[cfg(all(unix, feature = "mcp-daemon"))]
mod unixd_daemon_tests {
    use std::{
        io::{self, Cursor, Write},
        os::unix::net::UnixListener,
        path::{Path, PathBuf},
        process::Stdio,
        sync::{Arc, Mutex, PoisonError},
        thread,
        time::{Duration, Instant},
    };

    use indoc::indoc;
    #[cfg(target_os = "macos")]
    use kiban::mcp_daemon::render_launchd_plist;
    #[cfg(target_os = "linux")]
    use kiban::mcp_daemon::render_systemd_unit_set;
    use kiban::{
        McpConfig, McpDaemonConfig, McpDaemonError, ServeMode, SymbolicMcpServer,
        core::daemon_os::Shutdown,
        mcp_daemon::{
            bridge_stdio_io_with_default_dir, is_daemon_socket_live, serve_daemon, serve_unixd,
        },
    };
    use serde_json::Value;

    use crate::common::{Suite, kiban_cmd};

    #[derive(Clone, Default)]
    struct SharedBuf(Arc<Mutex<Vec<u8>>>);

    impl SharedBuf {
        fn snapshot(&self) -> String {
            let bytes = self
                .0
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clone();
            String::from_utf8_lossy(&bytes).into_owned()
        }
    }

    impl Write for SharedBuf {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.0
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .extend_from_slice(buf);
            Ok(buf.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    fn wait_until_socket_live(socket: &Path) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline && !is_daemon_socket_live(socket) {
            thread::sleep(Duration::from_millis(15));
        }
        assert!(
            is_daemon_socket_live(socket),
            "daemon socket {} never became live",
            socket.display()
        );
    }

    fn call_bridge(cfg: &McpDaemonConfig, dir: &Path, payload: &str) -> Vec<Value> {
        let out = SharedBuf::default();
        let res = bridge_stdio_io_with_default_dir(cfg, dir, Cursor::new(payload), out.clone());
        assert!(res.is_ok(), "bridge call failed: {res:?}");
        out.snapshot()
            .lines()
            .filter(|line| !line.trim().is_empty())
            .map(|line| serde_json::from_str(line).unwrap_or(Value::Null))
            .collect()
    }

    #[test]
    fn serve_unixd_handles_request_and_exits_on_shutdown() {
        let suite = Suite::new("mcp-serve-unixd").expect("suite");
        let repo = suite.scenario("repo").expect("repo");
        repo.file("src/lib.rs", "pub fn direct_unixd_sym() -> i32 { 7 }\n")
            .expect("lib.rs");
        let sock_dir = suite.scenario("sock").expect("sock");
        let socket_path = sock_dir.path().join("direct.sock");
        let listener = UnixListener::bind(&socket_path).expect("bind unix listener");
        let daemon_cfg = McpDaemonConfig::builder()
            .socket_path(socket_path.clone())
            .build();
        let server_cfg = daemon_cfg.server_config().clone();
        let server = SymbolicMcpServer::new_daemon(repo.path().to_path_buf(), McpConfig::default());
        let shutdown = Shutdown::new();

        let srv_thread = {
            let stop = shutdown.clone();
            thread::spawn(move || serve_unixd(server, &listener, &server_cfg, &stop))
        };
        wait_until_socket_live(&socket_path);

        let payload = indoc! {r#"
            {"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"kiban_symbols","arguments":{"query":"direct_unixd_sym"}}}
        "#};
        let replies = call_bridge(&daemon_cfg, repo.path(), payload);
        assert_eq!(
            replies[0]["result"]["structuredContent"]["matches"][0]["name"].as_str(),
            Some("direct_unixd_sym")
        );

        shutdown.request();
        srv_thread
            .join()
            .expect("join serve_unixd")
            .expect("serve_unixd clean shutdown");
    }

    #[test]
    fn shared_unixd_daemon_serves_two_repos_and_watches_live_edits() {
        let suite = Suite::new("mcp-uds").expect("suite");
        let repo_a = suite.scenario("a").expect("repo a");
        let repo_b = suite.scenario("b").expect("repo b");
        repo_a
            .file("src/alpha.rs", "pub fn alpha_only() -> i32 { 1 }\n")
            .expect("alpha.rs");
        repo_b
            .file("src/beta.rs", "pub fn beta_only() -> i32 { 2 }\n")
            .expect("beta.rs");

        let sock_dir = suite.scenario("sock").expect("sock dir");
        let socket_path = sock_dir.path().join("k.sock");
        let daemon_cfg = McpDaemonConfig::builder()
            .socket_path(socket_path.clone())
            .build();
        let mcp_cfg = McpConfig {
            daemon_idle_timeout_secs: 60,
            ..McpConfig::default()
        };
        let server = SymbolicMcpServer::new_daemon(repo_a.path().to_path_buf(), mcp_cfg);
        let shutdown = Shutdown::new();

        let srv_thread = {
            let cfg = daemon_cfg.clone();
            let stop = shutdown.clone();
            thread::spawn(move || serve_daemon(server, &cfg, ServeMode::Managed, &stop))
        };
        wait_until_socket_live(&socket_path);

        let req_a = indoc! {r#"
            {"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}
            {"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"kiban_symbols","arguments":{"query":"alpha_only"}}}
        "#};
        let req_b = indoc! {r#"
            {"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}
            {"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"kiban_symbols","arguments":{"query":"beta_only"}}}
        "#};
        let cfg_a = daemon_cfg.clone();
        let cfg_b = daemon_cfg.clone();
        let path_a = repo_a.path().to_path_buf();
        let path_b = repo_b.path().to_path_buf();
        let h_a = thread::spawn(move || call_bridge(&cfg_a, &path_a, req_a));
        let h_b = thread::spawn(move || call_bridge(&cfg_b, &path_b, req_b));
        let replies_a = h_a.join().expect("join a");
        let replies_b = h_b.join().expect("join b");

        assert_eq!(
            replies_a[1]["result"]["structuredContent"]["matches"][0]["name"].as_str(),
            Some("alpha_only")
        );
        assert_eq!(
            replies_b[1]["result"]["structuredContent"]["matches"][0]["name"].as_str(),
            Some("beta_only")
        );

        let warm_req = indoc! {r#"
            {"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"kiban_symbols","arguments":{"query":"alpha_only"}}}
        "#};
        let warm_replies = call_bridge(&daemon_cfg, repo_a.path(), warm_req);
        assert_eq!(
            warm_replies[0]["result"]["structuredContent"]["refreshed_files"].as_u64(),
            Some(0)
        );

        repo_a
            .file("src/alpha.rs", "pub fn alpha_renamed() -> i32 { 99 }\n")
            .expect("edit alpha.rs");
        repo_a
            .file("src/newly_added.rs", "pub fn fresh_symbol() -> i32 { 7 }\n")
            .expect("create newly_added.rs");
        let deadline = Instant::now() + Duration::from_secs(3);
        let mut observed_rename = false;
        let mut observed_new_file = false;
        let check_req = indoc! {r#"
            {"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"kiban_symbols","arguments":{"query":"alpha_renamed"}}}
            {"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"kiban_symbols","arguments":{"query":"fresh_symbol"}}}
        "#};
        while Instant::now() < deadline {
            let replies = call_bridge(&daemon_cfg, repo_a.path(), check_req);
            observed_rename = replies.first().is_some_and(|val| {
                val["result"]["structuredContent"]["matches"]
                    .as_array()
                    .is_some_and(|arr| arr.iter().any(|m| m["name"] == "alpha_renamed"))
            });
            observed_new_file = replies.get(1).is_some_and(|val| {
                val["result"]["structuredContent"]["matches"]
                    .as_array()
                    .is_some_and(|arr| arr.iter().any(|m| m["name"] == "fresh_symbol"))
            });
            if observed_rename && observed_new_file {
                break;
            }
            thread::sleep(Duration::from_millis(40));
        }
        assert!(observed_rename, "native watcher must observe live edit");
        assert!(observed_new_file, "directory watch must observe new file");

        shutdown.request();
        srv_thread
            .join()
            .expect("join server")
            .expect("clean daemon shutdown");
        assert!(
            !socket_path.exists(),
            "daemon shutdown must unlink its socket file"
        );
    }

    #[test]
    fn unixd_daemon_rejects_second_lock_and_recovers_stale_socket() {
        let suite = Suite::new("mcp-uds-lock").expect("suite");
        let repo = suite.scenario("repo").expect("repo");
        repo.file("src/lib.rs", "pub fn ok() -> i32 { 1 }\n")
            .expect("lib.rs");

        let sock_dir = suite.scenario("sock").expect("sock dir");
        let socket_path = sock_dir.path().join("k.sock");
        let daemon_cfg = McpDaemonConfig::builder()
            .socket_path(socket_path.clone())
            .build();
        let server = SymbolicMcpServer::new_daemon(repo.path().to_path_buf(), McpConfig::default());
        let shutdown = Shutdown::new();

        let srv_thread = {
            let cfg = daemon_cfg.clone();
            let stop = shutdown.clone();
            thread::spawn(move || serve_daemon(server, &cfg, ServeMode::Managed, &stop))
        };
        wait_until_socket_live(&socket_path);

        let dup_server =
            SymbolicMcpServer::new_daemon(repo.path().to_path_buf(), McpConfig::default());
        let dup_err = serve_daemon(
            dup_server,
            &daemon_cfg,
            ServeMode::Managed,
            &Shutdown::new(),
        )
        .expect_err("second daemon must reject");
        assert!(
            matches!(dup_err, McpDaemonError::DaemonAlreadyRunning { path: _ }),
            "unexpected error: {dup_err:?}"
        );

        shutdown.request();
        srv_thread
            .join()
            .expect("join server")
            .expect("clean shutdown");
        assert!(!socket_path.exists(), "socket unlinked on exit");

        let stale_listener = UnixListener::bind(&socket_path).expect("bind stale");
        drop(stale_listener);
        assert!(socket_path.exists());
        let shutdown2 = Shutdown::new();
        let stop2 = shutdown2.clone();
        let srv2 = SymbolicMcpServer::new_daemon(repo.path().to_path_buf(), McpConfig::default());
        let h2 = thread::spawn(move || serve_daemon(srv2, &daemon_cfg, ServeMode::Managed, &stop2));
        wait_until_socket_live(&socket_path);
        shutdown2.request();
        h2.join().expect("join 2").expect("clean start after stale");
    }

    #[test]
    fn cli_daemon_bridges_stdio_rejects_masked_socket_and_exits_on_idle() {
        let suite = Suite::new("mcp-cli-daemon").expect("suite");
        let repo = suite.scenario("repo").expect("repo");
        repo.file("src/lib.rs", "pub fn cli_daemon_sym() -> i32 { 1 }\n")
            .expect("lib.rs");
        let sock_dir = suite.scenario("sock").expect("sock");
        let primary_path = sock_dir.path().join("one.sock");
        let idle_path = sock_dir.path().join("two.sock");
        let primary_sock = primary_path.display().to_string();
        let idle_sock = idle_path.display().to_string();

        let daemon_primary = kiban_cmd()
            .current_dir(repo.path())
            .args([
                "mcp",
                "--daemon",
                "--socket",
                &primary_sock,
                "--idle-timeout",
                "2",
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn daemon a");
        wait_until_socket_live(&primary_path);
        let daemon_idle = kiban_cmd()
            .current_dir(repo.path())
            .args([
                "mcp",
                "--daemon",
                "--socket",
                &idle_sock,
                "--idle-timeout",
                "1",
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn daemon b");
        wait_until_socket_live(&idle_path);

        let rejected = kiban_cmd()
            .current_dir(repo.path())
            .args(["mcp", "--socket", &primary_sock, "--tools", "-*,kiban_map"])
            .stdin(Stdio::null())
            .output()
            .expect("masked socket call");
        assert!(!rejected.status.success());

        let mut client = kiban_cmd()
            .current_dir(repo.path())
            .args(["mcp", "--socket", &primary_sock])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn bridged mcp client");
        {
            let mut stdin = client.stdin.take().expect("client stdin");
            let payload = indoc! {r#"
                {"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"kiban_symbols","arguments":{"query":"cli_daemon_sym"}}}
            "#};
            stdin.write_all(payload.as_bytes()).expect("write request");
        }
        let client_out = client.wait_with_output().expect("client wait");
        assert!(client_out.status.success());
        let reply: Value =
            serde_json::from_str(String::from_utf8(client_out.stdout).expect("utf8").trim())
                .expect("json reply");
        assert_eq!(
            reply["result"]["structuredContent"]["matches"][0]["name"].as_str(),
            Some("cli_daemon_sym")
        );

        let out_idle = daemon_idle.wait_with_output().expect("daemon b idle exit");
        let out_primary = daemon_primary
            .wait_with_output()
            .expect("daemon a idle exit");
        assert!(out_idle.status.success());
        assert!(out_primary.status.success());
    }

    #[test]
    fn service_unit_renderer_emits_mcp_daemon_activation_units() {
        let cfg = McpDaemonConfig::builder()
            .socket_path(PathBuf::from("/tmp/kiban-test/kiban-mcp.sock"))
            .service_idle_timeout_secs(900)
            .build()
            .with_service_overrides(
                Some("-*,kiban_map".to_owned()),
                Some(PathBuf::from("/tmp/repo")),
            );
        let program = Path::new("/usr/local/bin/kiban");

        #[cfg(target_os = "linux")]
        {
            let (sockets, service_unit) =
                render_systemd_unit_set(program, &cfg).expect("render systemd");
            let has_exec = service_unit.contains(
                r#"ExecStart="/usr/local/bin/kiban" "mcp" "--daemon" "--idle-timeout" "900" "--tools" "-*,kiban_map" "--dir" "/tmp/repo""#,
            );
            let has_sock = sockets
                .iter()
                .any(|(_, body)| body.contains("ListenStream=/tmp/kiban-test/kiban-mcp.sock"));
            assert!(
                has_exec && has_sock,
                "systemd units missing expected ExecStart/ListenStream: {service_unit} | {sockets:?}"
            );
        }

        #[cfg(target_os = "macos")]
        {
            let plist = render_launchd_plist(program, &cfg).expect("render launchd");
            let expected = plist.contains("<string>/usr/local/bin/kiban</string>")
                && plist.contains("<string>--daemon</string>")
                && plist.contains("<string>--idle-timeout</string>")
                && plist.contains("<string>900</string>")
                && plist.contains("<string>--tools</string>")
                && plist.contains("<string>-*,kiban_map</string>")
                && plist.contains("<string>--dir</string>")
                && plist.contains("<string>/tmp/repo</string>")
                && plist.contains("/tmp/kiban-test/kiban-mcp.sock");
            assert!(expected, "launchd plist missing expected entries: {plist}");
        }
    }
}
