use std::{
    fs,
    io::{self, BufRead, BufReader, Error, ErrorKind, Read, Write},
    path::Path,
    process::{Child, ChildStdin, ChildStdout, Command, ExitCode, Stdio},
};

use indoc::indoc;
use insta::assert_snapshot;
use rstest::rstest;
use serde_json::{Value, json};

use crate::common::{Suite, repo_filtered_settings, run_kiban_bin};

const KIBAN_BIN: &str = env!("CARGO_BIN_EXE_kiban");

#[test]
fn task_queue_validates_closed_unknown_nested_and_inline_suppressions() {
    let suite = Suite::new("f6-task-queue-core").expect("create suite");
    let repo = suite.scenario("repo").expect("create scenario");

    repo.file(
        ".kiban/init.luau",
        indoc! {r#"
            configure "disable" {
                on_unused_disable = "ignore",
            }
            ignore {
                on_unused_ignore = "ignore",
                on_missing_reason = "ignore",
                { paths = { "legacy/**" }, reason = "legacy code", task = "T-999" },
            }
            task_queue {
                enabled = true,
                on_unknown_task = "error",
                on_closed_task = "error",
                on_missing_removal_criteria = "warn",
                require_task_for_rules = { "arch/*" },
                require_task_on_ignore = false,
            }
        "#},
    )
    .expect("write init.luau");

    repo.file(
        "tasks.yaml",
        indoc! {"
            tasks:
              - id: T-104
                status: done
              - id: T-202
                status: open
                acceptance_criteria: refactor parser without mentioning rule
              - id: T-303
                status: open
                acceptance_criteria:
                  - remove dup/exact skip in src/clean.rs
        "},
    )
    .expect("write tasks.yaml");

    repo.file("legacy/old.rs", "pub fn old() {}\n")
        .expect("write legacy");
    repo.file(
        "pkg/.kibanignore",
        indoc! {"
            # reason: temporary generated dump
            # task: T-104
            gen/**
        "},
    )
    .expect("write nested ignore");
    repo.file("pkg/gen/a.rs", "pub fn a() {}\n")
        .expect("write gen");

    repo.file(
        "src/parser.rs",
        indoc! {"
            // kiban-disable-next-line dup/exact -- task:T-104
            pub fn parse() {}
        "},
    )
    .expect("write parser.rs");
    repo.file(
        "src/warn.rs",
        indoc! {"
            // kiban-disable-next-line dup/exact -- task:T-202
            pub fn warn_only() {}
        "},
    )
    .expect("write warn.rs");
    repo.file(
        "src/clean.rs",
        indoc! {"
            // kiban-disable-next-line dup/exact -- task:T-303
            pub fn clean() {}
        "},
    )
    .expect("write clean.rs");
    repo.file(
        "src/protected.rs",
        indoc! {"
            // kiban-disable-next-line arch/layers -- temporary
            pub fn layer() {}
            // kiban-disable-next-line style/line-limit -- temporary
            pub fn style_ok() {}
        "},
    )
    .expect("write protected.rs");

    let dir_str = repo.path().display().to_string();
    let (code, term_out, stderr) = run_kiban_bin(&[
        "check",
        "--dir",
        &dir_str,
        "--no-cache",
        "--format",
        "terminal",
        "--no-color",
    ]);
    assert_eq!(code, ExitCode::FAILURE, "stderr={stderr}");
    repo_filtered_settings(repo.path())
        .bind(|| assert_snapshot!("task_queue_audit_terminal", term_out.trim()));

    let (off_code, off_stdout, off_stderr) = run_kiban_bin(&[
        "check",
        "--dir",
        &dir_str,
        "--no-task-queue",
        "--no-cache",
        "--format",
        "json",
    ]);
    assert_eq!(off_code, ExitCode::SUCCESS, "stderr={off_stderr}");
    let off_parsed: Value = serde_json::from_str(&off_stdout).expect("valid json");
    assert_eq!(
        off_parsed["diagnostics"].as_array().map(Vec::len),
        Some(0),
        "--no-task-queue must suppress all task-queue diagnostics"
    );
}

#[rstest]
#[case::luau_default(None, None, 0)]
#[case::env_overrides_luau(Some("alt.json"), None, 1)]
#[case::cli_flag_beats_env(Some("alt.json"), Some("queue.json"), 0)]
fn task_queue_custom_json_schema_and_cli_env_override_order(
    #[case] env_source: Option<&str>,
    #[case] cli_source: Option<&str>,
    #[case] expected_code: i32,
) {
    let suite = Suite::new("f6-custom-json").expect("create suite");
    let repo = suite.scenario("repo").expect("create scenario");

    repo.file(
        ".kiban/init.luau",
        indoc! {r#"
            configure "disable" {
                on_unused_disable = "ignore",
            }
            task_queue {
                sources = { "queue.json" },
                id_field = "key",
                status_field = "state",
                open_statuses = { "active" },
                closed_statuses = { "shipped" },
            }
        "#},
    )
    .expect("write init.luau");

    repo.file(
        "queue.json",
        r#"{"tasks":[{"key":"Q-1","state":"active"}]}"#,
    )
    .expect("write queue.json");
    repo.file("alt.json", r#"{"tasks":[{"key":"Q-1","state":"shipped"}]}"#)
        .expect("write alt.json");
    repo.file(
        "src/lib.rs",
        indoc! {"
            // kiban-disable-next-line dup/exact -- task:Q-1
            pub fn ok() {}
        "},
    )
    .expect("write lib.rs");

    let dir_str = repo.path().display().to_string();
    let mut cmd = Command::new(KIBAN_BIN);
    cmd.args(["check", "--dir", &dir_str, "--no-cache", "--format", "json"]);
    if let Some(env_val) = env_source {
        cmd.env("KIBAN_TASK_SOURCE", env_val);
    }
    if let Some(flag_val) = cli_source {
        cmd.args(["--task-source", flag_val]);
    }
    let output = cmd.output().expect("run check");
    assert_eq!(
        output.status.code(),
        Some(expected_code),
        "precedence mismatch for env={env_source:?} cli={cli_source:?}: stdout={}",
        String::from_utf8_lossy(&output.stdout)
    );
}

#[test]
fn lsp_editing_tasks_yaml_rebuilds_index_and_flags_open_buffer() {
    let suite = Suite::new("f6-lsp-live").expect("create suite");
    let repo = suite.scenario("repo").expect("create scenario");
    let xdg = suite.scenario("xdg").expect("create xdg");

    repo.file(
        ".kiban/init.luau",
        indoc! {r#"
            configure "disable" {
                on_unused_disable = "ignore",
            }
            task_queue {
                enabled = true,
                on_closed_task = "error",
            }
        "#},
    )
    .expect("write init.luau");
    repo.file(
        "tasks.yaml",
        indoc! {"
            tasks:
              - id: T-104
                status: open
        "},
    )
    .expect("write tasks.yaml");
    let src_text = indoc! {"
        // kiban-disable-next-line dup/exact -- task:T-104
        pub fn parse() {}
    "};
    repo.file("src/parser.rs", src_text)
        .expect("write parser.rs");

    let mut lsp = MiniLsp::spawn(repo.path(), xdg.path()).expect("spawn kiban lsp");
    let parser_uri = file_uri(&repo.path().join("src/parser.rs"));
    let tasks_uri = file_uri(&repo.path().join("tasks.yaml"));

    let initial = lsp
        .did_open(&parser_uri, "rust", src_text)
        .expect("initial diagnostics");
    assert_eq!(
        initial,
        Vec::<Value>::new(),
        "open T-104 should produce no diagnostics: {initial:?}"
    );

    let closed_yaml = indoc! {"
        tasks:
          - id: T-104
            status: done
    "};
    lsp.notify(
        "textDocument/didOpen",
        &json!({
            "textDocument": {
                "uri": tasks_uri,
                "languageId": "yaml",
                "version": 1,
                "text": closed_yaml
            }
        }),
    )
    .expect("didOpen tasks.yaml");

    let refreshed = lsp
        .wait_diagnostics(&parser_uri)
        .expect("refreshed parser diagnostics");
    assert!(
        refreshed
            .iter()
            .any(|d| d["code"].as_str() == Some("kiban/closed-task")),
        "closing T-104 in tasks.yaml must flag open parser.rs immediately: {refreshed:?}"
    );

    lsp.shutdown().expect("shutdown lsp");
}

#[test]
fn lsp_gates_phase2_task_resolver_behind_trust_store() {
    let suite = Suite::new("f6-lsp-trust").expect("create suite");
    let repo = suite.scenario("repo").expect("create scenario");
    let xdg = suite.scenario("xdg").expect("create xdg");

    repo.file(
        ".kiban/init.luau",
        indoc! {r#"
            configure "disable" {
                on_unused_disable = "ignore",
            }
        "#},
    )
    .expect("write init.luau");
    repo.file(
        ".kiban/checks/task_resolver.luau",
        indoc! {r#"
            task_queue {
                enabled = true,
                sources = {},
                resolve = function(_ctx)
                    local raw = fs.read("tracker.json")
                    return json.parse(raw)
                end,
            }
        "#},
    )
    .expect("write task_resolver.luau");
    repo.file(
        "tracker.json",
        r#"[{"id":"T-505","status":"done","criteria":"remove skip"}]"#,
    )
    .expect("write tracker.json");
    let src_text = indoc! {"
        // kiban-disable-next-line dup/exact -- task:T-505
        pub fn run() {}
    "};
    repo.file("src/app.rs", src_text).expect("write app.rs");

    let app_uri = file_uri(&repo.path().join("src/app.rs"));

    let mut untrusted_lsp = MiniLsp::spawn(repo.path(), xdg.path()).expect("spawn untrusted lsp");
    let untrusted_diags = untrusted_lsp
        .did_open(&app_uri, "rust", src_text)
        .expect("untrusted diagnostics");
    assert_eq!(
        untrusted_diags,
        Vec::<Value>::new(),
        "untrusted LSP session must skip Phase-2 task resolver: {untrusted_diags:?}"
    );
    untrusted_lsp.shutdown().expect("shutdown untrusted lsp");

    let trust_out = Command::new(KIBAN_BIN)
        .args(["trust", "--dir", &repo.path().display().to_string()])
        .env("XDG_CACHE_HOME", xdg.path().join("cache"))
        .env("XDG_CONFIG_HOME", xdg.path().join("config"))
        .env("XDG_DATA_HOME", xdg.path().join("data"))
        .env("XDG_STATE_HOME", xdg.path().join("state"))
        .output()
        .expect("run kiban trust");
    assert!(
        trust_out.status.success(),
        "kiban trust failed: {}",
        String::from_utf8_lossy(&trust_out.stderr)
    );

    let mut trusted_lsp = MiniLsp::spawn(repo.path(), xdg.path()).expect("spawn trusted lsp");
    let trusted_diags = trusted_lsp
        .did_open(&app_uri, "rust", src_text)
        .expect("trusted diagnostics");
    assert!(
        trusted_diags
            .iter()
            .any(|d| d["code"].as_str() == Some("kiban/closed-task")),
        "trusted LSP session must execute Phase-2 task resolver and flag T-505: {trusted_diags:?}"
    );
    trusted_lsp.shutdown().expect("shutdown trusted lsp");
}

fn file_uri(path: &Path) -> String {
    let canon = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    format!("file://{}", canon.display())
}

struct MiniLsp {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    next_id: i64,
}

impl MiniLsp {
    fn spawn(repo_root: &Path, xdg_root: &Path) -> io::Result<Self> {
        let mut child = Command::new(KIBAN_BIN)
            .args(["lsp", "--dir", &repo_root.display().to_string()])
            .env("XDG_CACHE_HOME", xdg_root.join("cache"))
            .env("XDG_CONFIG_HOME", xdg_root.join("config"))
            .env("XDG_DATA_HOME", xdg_root.join("data"))
            .env("XDG_STATE_HOME", xdg_root.join("state"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| Error::other("missing lsp stdin"))?;
        let stdout = BufReader::new(
            child
                .stdout
                .take()
                .ok_or_else(|| Error::other("missing lsp stdout"))?,
        );
        let mut client = Self {
            child,
            stdin,
            stdout,
            next_id: 1,
        };
        let uri = file_uri(repo_root);
        let init_resp = client.request(
            "initialize",
            &json!({
                "capabilities": {},
                "workspaceFolders": [{ "uri": uri, "name": "repo" }]
            }),
        )?;
        if init_resp.get("result").is_none() {
            return Err(Error::other(format!("initialize failed: {init_resp}")));
        }
        client.notify("initialized", &json!({}))?;
        Ok(client)
    }

    fn send(&mut self, msg: &Value) -> io::Result<()> {
        let payload = serde_json::to_string(msg).map_err(Error::other)?;
        let header = format!("Content-Length: {}\r\n\r\n", payload.len());
        self.stdin.write_all(header.as_bytes())?;
        self.stdin.write_all(payload.as_bytes())?;
        self.stdin.flush()
    }

    fn read_msg(&mut self) -> io::Result<Value> {
        let mut content_len: Option<usize> = None;
        loop {
            let mut line = String::new();
            if self.stdout.read_line(&mut line)? == 0 {
                return Err(Error::new(ErrorKind::UnexpectedEof, "unexpected EOF"));
            }
            let trimmed = line.trim();
            if trimmed.is_empty() {
                break;
            }
            if let Some(rest) = trimmed.strip_prefix("Content-Length:") {
                content_len = rest.trim().parse::<usize>().ok();
            }
        }
        let len = content_len.ok_or_else(|| Error::other("missing Content-Length"))?;
        let mut buf = vec![0u8; len];
        self.stdout.read_exact(&mut buf)?;
        serde_json::from_slice(&buf).map_err(Error::other)
    }

    fn request(&mut self, method: &str, params: &Value) -> io::Result<Value> {
        let id = self.next_id;
        self.next_id += 1;
        self.send(&json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }))?;
        loop {
            let msg = self.read_msg()?;
            if msg.get("id").and_then(Value::as_i64) == Some(id) {
                return Ok(msg);
            }
        }
    }

    fn notify(&mut self, method: &str, params: &Value) -> io::Result<()> {
        self.send(&json!({ "jsonrpc": "2.0", "method": method, "params": params }))
    }

    fn did_open(&mut self, uri: &str, lang: &str, text: &str) -> io::Result<Vec<Value>> {
        self.notify(
            "textDocument/didOpen",
            &json!({
                "textDocument": { "uri": uri, "languageId": lang, "version": 1, "text": text }
            }),
        )?;
        self.wait_diagnostics(uri)
    }

    fn wait_diagnostics(&mut self, expected_uri: &str) -> io::Result<Vec<Value>> {
        loop {
            let msg = self.read_msg()?;
            if msg.get("method").and_then(Value::as_str) == Some("textDocument/publishDiagnostics")
                && msg["params"]["uri"].as_str() == Some(expected_uri)
            {
                return Ok(msg["params"]["diagnostics"]
                    .as_array()
                    .cloned()
                    .unwrap_or_default());
            }
        }
    }

    fn shutdown(mut self) -> io::Result<()> {
        let _ = self.request("shutdown", &Value::Null)?;
        self.notify("exit", &Value::Null)?;
        drop(self.stdin);
        let status = self.child.wait()?;
        if !status.success() {
            return Err(Error::other(format!("kiban lsp exited with {status}")));
        }
        Ok(())
    }
}
