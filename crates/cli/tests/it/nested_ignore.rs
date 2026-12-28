use std::{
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
fn nested_kibanignore_precedence_audits_and_cli_env_override_order() {
    let suite = Suite::new("f1-nested-ignore").expect("create suite");
    let repo = suite.scenario("repo").expect("create scenario");

    repo.file(
        ".kiban/init.luau",
        indoc! {r#"
            rule "custom/no-todo" {
                lang = "rust",
                on = "line_comment",
                pattern = "TODO",
                message = "no TODO comments",
            }
            ignore {
                on_unused_ignore = "error",
                on_missing_reason = "error",
                { paths = { "fixtures/**" }, reason = "test fixtures" },
            }
        "#},
    )
    .expect("write init.luau");

    repo.file("fixtures/other.rs", "// TODO skipped by root\n")
        .expect("write fixtures/other.rs");
    repo.file(
        "fixtures/gold/.kibanignore",
        indoc! {"
            # reason: golden fixture must remain checked
            !valid.rs
        "},
    )
    .expect("write fixtures/gold/.kibanignore");
    repo.file("fixtures/gold/valid.rs", "// TODO negated back in\n")
        .expect("write fixtures/gold/valid.rs");

    repo.file(
        "crates/a/.kibanignore",
        indoc! {"
            # reason: generated temp files in crate a
            *.tmp.rs

            # reason: unused rule downgraded locally
            # on-unused: warn
            unused_only/*.rs
        "},
    )
    .expect("write crates/a/.kibanignore");
    repo.file("crates/a/sample.tmp.rs", "// TODO skipped in crate a\n")
        .expect("write crates/a/sample.tmp.rs");
    repo.file("crates/b/sample.tmp.rs", "// TODO checked in crate b\n")
        .expect("write crates/b/sample.tmp.rs");

    repo.file("pkg/.kibanignore", "legacy/*.rs\n")
        .expect("write pkg/.kibanignore");
    repo.file("pkg/legacy/old.rs", "// TODO skipped by pkg\n")
        .expect("write pkg/legacy/old.rs");

    let dir_str = repo.path().display().to_string();
    let (code, term_out, _stderr) = run_kiban_bin(&[
        "check",
        "--dir",
        &dir_str,
        "--no-cache",
        "--format",
        "terminal",
        "--no-color",
    ]);
    assert_eq!(code, ExitCode::FAILURE);
    repo_filtered_settings(repo.path())
        .bind(|| assert_snapshot!("nested_ignore_audit_terminal", term_out.trim()));

    let (_code, no_nested_out, _err) = run_kiban_bin(&[
        "check",
        "--dir",
        &dir_str,
        "--no-nested-ignore",
        "--no-cache",
        "--format",
        "json",
    ]);
    assert_eq!(
        diagnostic_paths(&no_nested_out),
        vec![
            "crates/a/sample.tmp.rs",
            "crates/b/sample.tmp.rs",
            "pkg/legacy/old.rs",
        ],
        "--no-nested-ignore must ignore .kibanignore files and apply only root rules"
    );
}

#[rstest]
#[case::luau_default(None, None, &["packages/api/alt/b.rs", "packages/api/flag/c.rs"])]
#[case::env_beats_luau(Some(".altignore"), None, &["packages/api/flag/c.rs", "packages/api/generated/a.rs"])]
#[case::cli_flag_beats_env(Some(".altignore"), Some(".flagignore"), &["packages/api/alt/b.rs", "packages/api/generated/a.rs"])]
fn nested_ignore_filename_override_precedence(
    #[case] env_file: Option<&str>,
    #[case] cli_file: Option<&str>,
    #[case] expected_paths: &[&str],
) {
    let suite = Suite::new("f1-nested-override").expect("create suite");
    let custom = suite.scenario("custom-name").expect("custom scenario");
    custom
        .file(
            ".kiban/init.luau",
            indoc! {r#"
                rule "custom/no-todo" {
                    lang = "rust",
                    on = "line_comment",
                    pattern = "TODO",
                    message = "no TODO",
                }
                ignore {
                    nested_filename = ".lintignore",
                    on_unused_ignore = "ignore",
                    on_missing_reason = "ignore",
                }
            "#},
        )
        .expect("write init.luau");
    custom
        .file("packages/api/.lintignore", "generated/**\n")
        .expect("write .lintignore");
    custom
        .file("packages/api/.altignore", "alt/**\n")
        .expect("write .altignore");
    custom
        .file("packages/api/.flagignore", "flag/**\n")
        .expect("write .flagignore");
    custom
        .file("packages/api/generated/a.rs", "// TODO gen\n")
        .expect("write gen");
    custom
        .file("packages/api/alt/b.rs", "// TODO alt\n")
        .expect("write alt");
    custom
        .file("packages/api/flag/c.rs", "// TODO flag\n")
        .expect("write flag");

    let custom_dir = custom.path().display().to_string();
    let mut cmd = Command::new(KIBAN_BIN);
    cmd.args([
        "check",
        "--dir",
        &custom_dir,
        "--no-cache",
        "--format",
        "json",
    ]);
    if let Some(env_val) = env_file {
        cmd.env("KIBAN_NESTED_IGNORE_FILE", env_val);
    }
    if let Some(flag_val) = cli_file {
        cmd.args(["--nested-ignore-file", flag_val]);
    }
    let out = cmd.output().expect("run check");
    assert_eq!(
        diagnostic_paths(&String::from_utf8_lossy(&out.stdout)),
        expected_paths,
        "override precedence must hold for env={env_file:?} cli={cli_file:?}"
    );

    if env_file.is_none() && cli_file.is_none() {
        let (_c, map_out, _e) = run_kiban_bin(&["map", "--dir", &custom_dir, "--format", "json"]);
        let map_json: Value = serde_json::from_str(&map_out).expect("map json");
        let files: Vec<&str> = map_json["files"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|f| f["path"].as_str())
            .collect();
        assert!(
            !files.contains(&"packages/api/generated/a.rs"),
            "kiban map must exclude files ignored by nested .lintignore: {files:?}"
        );
    }
}

#[test]
fn lsp_nested_kibanignore_live_edit_refreshes_subtree_and_matches_cli() {
    let suite = Suite::new("f1-lsp-nested-ignore").expect("suite");
    let sc = suite.scenario("repo").expect("scenario");
    let xdg_sc = suite.scenario("xdg").expect("xdg scenario");
    for sub in ["cache/.keep", "config/.keep", "data/.keep", "state/.keep"] {
        xdg_sc.file(sub, "").expect("seed xdg dir");
    }
    let xdg_root = xdg_sc.path();

    sc.file(
        ".kiban/init.luau",
        indoc! {r#"
            rule "custom/no-todo" {
              lang = "rust",
              on = "line_comment",
              pattern = "TODO",
              message = "no TODO comments",
            }
            ignore {
              on_missing_reason = "error",
              on_unused_ignore = "warn",
            }
        "#},
    )
    .expect("init.luau");

    let a_src = indoc! {"
        // TODO in crate a
        pub fn a() -> i32 { 1 }
    "};
    let b_src = indoc! {"
        // TODO in crate b
        pub fn b() -> i32 { 2 }
    "};
    sc.file("crates/a/target.rs", a_src)
        .expect("crates/a/target.rs");
    sc.file("crates/b/sibling.rs", b_src)
        .expect("crates/b/sibling.rs");

    let mut lsp = MiniLsp::spawn(sc.path(), xdg_root).expect("spawn lsp");
    let a_uri = file_uri(&sc.path().join("crates/a/target.rs"));
    let b_uri = file_uri(&sc.path().join("crates/b/sibling.rs"));
    let ignore_uri = file_uri(&sc.path().join("crates/a/.kibanignore"));

    assert_eq!(
        lsp.did_open(&a_uri, "rust", a_src).expect("open a").len(),
        1,
        "crate a initially reports TODO"
    );
    assert_eq!(
        lsp.did_open(&b_uri, "rust", b_src).expect("open b").len(),
        1,
        "crate b initially reports TODO"
    );

    let ignore_v1 = "target.rs\n";
    sc.file("crates/a/.kibanignore", ignore_v1)
        .expect("write crates/a/.kibanignore");
    lsp.notify(
        "textDocument/didOpen",
        &json!({
            "textDocument": {
                "uri": ignore_uri,
                "languageId": "ignore",
                "version": 1,
                "text": ignore_v1,
            }
        }),
    )
    .expect("didOpen .kibanignore");

    let (saw_ignore_diag, saw_a_cleared) = lsp
        .wait_ignore_and_cleared(&ignore_uri, &a_uri)
        .expect("wait ignore refresh");
    assert!(saw_ignore_diag, "missing-reason reported on .kibanignore");
    assert!(saw_a_cleared, "crate a diagnostics cleared on ignore edit");

    let repo_str = sc.path().to_string_lossy().into_owned();
    let (_c, cli_stdout, _e) = run_kiban_bin(&[
        "check",
        "--dir",
        &repo_str,
        "--no-cache",
        "--format",
        "json",
    ]);
    assert_eq!(
        diagnostic_paths(&cli_stdout),
        vec!["crates/a/.kibanignore", "crates/b/sibling.rs"],
        "CLI must skip crates/a/target.rs just like LSP and still report crate b + missing reason"
    );

    let ignore_v2 = indoc! {"
        # reason: re-include target
        target.rs
        !target.rs
    "};
    lsp.notify(
        "textDocument/didChange",
        &json!({
            "textDocument": { "uri": ignore_uri, "version": 2 },
            "contentChanges": [{ "text": ignore_v2 }],
        }),
    )
    .expect("didChange .kibanignore");
    assert_eq!(
        lsp.wait_diagnostics(&a_uri).expect("wait restored a").len(),
        1,
        "negation in .kibanignore must restore diagnostics on open buffer immediately"
    );

    lsp.shutdown().expect("shutdown lsp");
}

fn diagnostic_paths(json_out: &str) -> Vec<String> {
    let Ok(parsed) = serde_json::from_str::<Value>(json_out) else {
        return Vec::new();
    };
    parsed["diagnostics"].as_array().map_or_default(|arr| {
        arr.iter()
            .filter_map(|d| d["path"].as_str().map(str::to_owned))
            .collect()
    })
}

fn file_uri(path: &Path) -> String {
    let canon = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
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

    fn wait_ignore_and_cleared(
        &mut self,
        ignore_uri: &str,
        target_uri: &str,
    ) -> io::Result<(bool, bool)> {
        let mut saw_ignore_diag = false;
        let mut saw_cleared = false;
        while !(saw_ignore_diag && saw_cleared) {
            let msg = self.read_msg()?;
            if msg.get("method").and_then(Value::as_str) != Some("textDocument/publishDiagnostics")
            {
                continue;
            }
            let uri = msg["params"]["uri"].as_str().unwrap_or("");
            let diags = msg["params"]["diagnostics"]
                .as_array()
                .cloned()
                .unwrap_or_default();
            if uri == ignore_uri {
                saw_ignore_diag = diags
                    .iter()
                    .any(|d| d["code"].as_str() == Some("kiban/missing-ignore-reason"));
            } else if uri == target_uri {
                saw_cleared = diags.is_empty();
            }
        }
        Ok((saw_ignore_diag, saw_cleared))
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
