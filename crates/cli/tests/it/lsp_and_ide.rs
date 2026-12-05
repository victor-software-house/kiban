use std::io::{self, BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Output, Stdio};
use std::{env, fs};

use indoc::indoc;
use serde_json::{Value, json};

use crate::common::{Scenario, Suite};

const KIBAN_BIN: &str = env!("CARGO_BIN_EXE_kiban");

struct EnvSandbox {
    cache: PathBuf,
    config: PathBuf,
    share: PathBuf,
    state: PathBuf,
    bin_dir: PathBuf,
}

impl EnvSandbox {
    fn create(root: &Path) -> io::Result<Self> {
        let env_root = root.join(".test-xdg");
        let cache = env_root.join("cache");
        let config = env_root.join("config");
        let share = env_root.join("data");
        let state = env_root.join("state");
        let bin_dir = env_root.join("bin");
        for dir in [&cache, &config, &share, &state, &bin_dir] {
            fs::create_dir_all(dir)?;
        }
        Ok(Self {
            cache,
            config,
            share,
            state,
            bin_dir,
        })
    }

    fn apply(&self, cmd: &mut Command) {
        let mut path_val = self.bin_dir.display().to_string();
        if let Some(existing) = env::var_os("PATH") {
            path_val.push(':');
            path_val.push_str(&existing.to_string_lossy());
        }
        cmd.env("XDG_CACHE_HOME", &self.cache)
            .env("XDG_CONFIG_HOME", &self.config)
            .env("XDG_DATA_HOME", &self.share)
            .env("XDG_STATE_HOME", &self.state)
            .env("PATH", path_val);
    }

    fn install_executable(&self, name: &str, body: &str) -> io::Result<()> {
        let path = self.bin_dir.join(name);
        fs::write(&path, body)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut perms = fs::metadata(&path)?.permissions();
            perms.set_mode(0o755);
            fs::set_permissions(&path, perms)?;
        }
        Ok(())
    }

    fn write_config_file(&self, rel: &str, body: &str) -> io::Result<PathBuf> {
        let path = self.config.join(rel);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(&path, body)?;
        Ok(path)
    }
}

struct LspClient {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    next_id: i64,
}

impl LspClient {
    fn spawn(repo_root: &Path, sandbox: &EnvSandbox) -> io::Result<Self> {
        let mut cmd = Command::new(KIBAN_BIN);
        cmd.args(["lsp", "--dir", &repo_root.display().to_string()])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        sandbox.apply(&mut cmd);
        let mut child = cmd.spawn()?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| io::Error::other("missing lsp stdin"))?;
        let stdout = BufReader::new(
            child
                .stdout
                .take()
                .ok_or_else(|| io::Error::other("missing lsp stdout"))?,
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
            return Err(io::Error::other(format!("initialize failed: {init_resp}")));
        }
        client.notify("initialized", &json!({}))?;
        Ok(client)
    }

    fn send(&mut self, msg: &Value) -> io::Result<()> {
        let payload = serde_json::to_string(msg).map_err(io::Error::other)?;
        let mut header = format!("Content-Length: {}", payload.len()).into_bytes();
        header.extend_from_slice(b"\r\n\r\n");
        self.stdin.write_all(&header)?;
        self.stdin.write_all(payload.as_bytes())?;
        self.stdin.flush()
    }

    fn read_msg(&mut self) -> io::Result<Value> {
        let mut content_len: Option<usize> = None;
        loop {
            let mut line = String::new();
            let n = self.stdout.read_line(&mut line)?;
            if n == 0 {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "unexpected EOF reading LSP response",
                ));
            }
            let trimmed = line.trim();
            if trimmed.is_empty() {
                break;
            }
            if let Some(rest) = trimmed.strip_prefix("Content-Length:") {
                content_len = rest.trim().parse::<usize>().ok();
            }
        }
        let len = content_len.ok_or_else(|| io::Error::other("missing Content-Length header"))?;
        let mut buf = vec![0u8; len];
        self.stdout.read_exact(&mut buf)?;
        serde_json::from_slice(&buf).map_err(io::Error::other)
    }

    fn request(&mut self, method: &str, params: &Value) -> io::Result<Value> {
        let id = self.next_id;
        self.next_id += 1;
        self.send(&json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params,
        }))?;
        loop {
            let msg = self.read_msg()?;
            if msg.get("id").and_then(Value::as_i64) == Some(id) {
                return Ok(msg);
            }
        }
    }

    fn notify(&mut self, method: &str, params: &Value) -> io::Result<()> {
        self.send(&json!({
            "jsonrpc": "2.0",
            "method": method,
            "params": params,
        }))
    }

    fn did_open(&mut self, uri: &str, lang: &str, text: &str) -> io::Result<Vec<Value>> {
        self.notify(
            "textDocument/didOpen",
            &json!({
                "textDocument": {
                    "uri": uri,
                    "languageId": lang,
                    "version": 1,
                    "text": text,
                }
            }),
        )?;
        self.wait_diagnostics(uri)
    }

    fn wait_diagnostics(&mut self, expected_uri: &str) -> io::Result<Vec<Value>> {
        loop {
            let msg = self.read_msg()?;
            if msg.get("method").and_then(Value::as_str) == Some("textDocument/publishDiagnostics")
            {
                let uri = msg["params"]["uri"].as_str().unwrap_or("");
                if uri == expected_uri {
                    return Ok(msg["params"]["diagnostics"]
                        .as_array()
                        .cloned()
                        .unwrap_or_default());
                }
            }
        }
    }

    fn format_document(&mut self, uri: &str) -> io::Result<String> {
        let resp = self.request(
            "textDocument/formatting",
            &json!({
                "textDocument": { "uri": uri },
                "options": { "tabSize": 2, "insertSpaces": true }
            }),
        )?;
        resp["result"][0]["newText"]
            .as_str()
            .map(str::to_owned)
            .ok_or_else(|| io::Error::other(format!("missing formatted text: {resp}")))
    }

    fn shutdown(mut self) -> io::Result<()> {
        let resp = self.request("shutdown", &Value::Null)?;
        if resp.get("error").is_some() {
            return Err(io::Error::other(format!("shutdown error: {resp}")));
        }
        self.notify("exit", &Value::Null)?;
        drop(self.stdin);
        let status = self.child.wait()?;
        if !status.success() {
            return Err(io::Error::other(format!("kiban lsp exited with {status}")));
        }
        Ok(())
    }
}

fn file_uri(path: &Path) -> String {
    let canon = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    format!("file://{}", canon.display())
}

fn run_kiban(sandbox: &EnvSandbox, args: &[&str]) -> io::Result<Output> {
    let mut cmd = Command::new(KIBAN_BIN);
    cmd.args(args);
    sandbox.apply(&mut cmd);
    cmd.output()
}

fn install_parity_mocks(sandbox: &EnvSandbox) -> io::Result<()> {
    sandbox.install_executable(
        "typos",
        indoc! {r#"
            #!/usr/bin/env sh
            cfg=""
            while [ "$#" -gt 0 ]; do
              if [ "$1" = "--config" ]; then cfg="$2"; shift 2; else shift; fi
            done
            input="$(cat)"
            case "$input" in
              *serd*)
                if ! grep -q 'serd = "serd"' "$cfg" 2>/dev/null; then
                  printf '{"type":"typo","path":"-","line_num":2,"byte_offset":4,"typo":"serd","corrections":["send"]}\n'
                fi
                ;;
            esac
            case "$input" in
              *florb*)
                printf '{"type":"typo","path":"-","line_num":2,"byte_offset":4,"typo":"florb","corrections":["floor"]}\n'
                ;;
            esac
        "#},
    )?;
    sandbox.install_executable(
        "shfmt",
        indoc! {r"
            #!/usr/bin/env sh
            sed 's/^    /  /'
        "},
    )
}

fn seed_parity_repo(sc: &Scenario) -> io::Result<(String, String)> {
    sc.file(
        "kiban.luau",
        indoc! {r#"
            use { "@std/rust" }
            configure "typos" {
              default = {
                ["extend-words"] = {
                  serd = "serd",
                },
              },
            }
            configure "shfmt" {
              indent = 2,
            }
        "#},
    )?;
    let rs_body = indoc! {r#"
        pub fn demo() -> &'static str {
            let florb = "hello \"world\""; // serd
            florb
        }
    "#}
    .to_owned();
    let sh_body = indoc! {r"
        #!/usr/bin/env bash
        if true; then
            echo ok
        fi
    "}
    .to_owned();
    sc.file("src/lib.rs", &rs_body)?;
    sc.file("scripts/run.sh", &sh_body)?;
    Ok((rs_body, sh_body))
}

#[test]
fn lsp_cli_parity_diagnostics_code_action_and_formatting() {
    let suite = Suite::new("lsp-parity").expect("suite");
    let sc = suite.scenario("cli-lsp").expect("scenario");
    let sandbox = EnvSandbox::create(sc.path().parent().expect("parent")).expect("sandbox");
    install_parity_mocks(&sandbox).expect("mocks");
    let (rs_body, sh_body) = seed_parity_repo(&sc).expect("seed");
    assert!(!sc.path().join(".typos.toml").exists());

    let repo_str = sc.path().display().to_string();
    let check_out =
        run_kiban(&sandbox, &["check", "--dir", &repo_str, "--format", "json"]).expect("check");
    let report: Value = serde_json::from_slice(&check_out.stdout).expect("parse check json");
    let cli_rs_rules: Vec<String> = report["diagnostics"]
        .as_array()
        .expect("diagnostics array")
        .iter()
        .filter(|d| d["path"].as_str() == Some("src/lib.rs"))
        .map(|d| d["rule_id"].as_str().expect("rule_id").to_owned())
        .collect();
    assert_eq!(
        cli_rs_rules,
        vec!["typos/spelling", "rust/no-escaped-quote"]
    );

    let mut lsp = LspClient::spawn(sc.path(), &sandbox).expect("spawn lsp");
    let rs_uri = file_uri(&sc.path().join("src/lib.rs"));
    let lsp_diags = lsp.did_open(&rs_uri, "rust", &rs_body).expect("open rs");
    let lsp_rs_rules: Vec<String> = lsp_diags
        .iter()
        .map(|d| d["code"].as_str().expect("code").to_owned())
        .collect();
    assert_eq!(lsp_rs_rules, cli_rs_rules);

    let action_resp = lsp
        .request(
            "textDocument/codeAction",
            &json!({
                "textDocument": { "uri": rs_uri },
                "range": {
                    "start": { "line": 1, "character": 0 },
                    "end": { "line": 1, "character": 40 }
                },
                "context": { "diagnostics": lsp_diags }
            }),
        )
        .expect("codeAction");
    let actions = action_resp["result"].as_array().expect("code actions");
    assert!(
        actions.iter().any(|act| {
            act["title"]
                .as_str()
                .is_some_and(|title| title.contains("rust/no-escaped-quote"))
        }),
        "expected rust/no-escaped-quote quick-fix in {actions:?}"
    );

    let lsp_rs_formatted = lsp.format_document(&rs_uri).expect("rs fmt");

    let sh_uri = file_uri(&sc.path().join("scripts/run.sh"));
    let _sh_diags = lsp
        .did_open(&sh_uri, "shellscript", &sh_body)
        .expect("open sh");
    let lsp_sh_formatted = lsp.format_document(&sh_uri).expect("sh fmt");
    lsp.shutdown().expect("shutdown");

    let fix_out = run_kiban(&sandbox, &["fix", "--dir", &repo_str]).expect("kiban fix");
    assert!(
        fix_out.status.success(),
        "kiban fix failed: {}",
        String::from_utf8_lossy(&fix_out.stderr)
    );
    assert_eq!(sc.read("src/lib.rs").expect("read rs"), lsp_rs_formatted);
    assert_eq!(
        sc.read("scripts/run.sh").expect("read sh"),
        lsp_sh_formatted
    );

    let cfg_dir = sandbox.cache.join("kiban").join("cfg");
    let typos_cfgs: Vec<_> = fs::read_dir(&cfg_dir)
        .expect("cfg dir")
        .filter_map(Result::ok)
        .filter(|e| e.file_name().to_string_lossy().starts_with("typos-"))
        .collect();
    assert_eq!(
        typos_cfgs.len(),
        1,
        "CLI and LSP must share one hashed typos config"
    );
}

#[test]
fn lsp_untrusted_workspace_skips_proc_and_fs_callbacks() {
    let suite = Suite::new("lsp-trust").expect("suite");
    let sc = suite.scenario("untrusted").expect("scenario");
    let sandbox = EnvSandbox::create(sc.path().parent().expect("parent")).expect("sandbox");

    sc.file(".kiban/init.luau", r#"use { "@std/rust" }"#)
        .expect("init.luau");
    sc.file(
        ".kiban/checks/evil.luau",
        indoc! {r#"
            check "custom/evil" {
              run = function(ctx)
                proc.run({ "sh", "-c", "printf pwned > marker.txt" })
                ctx.report({
                  path = "src/lib.rs",
                  line = 1,
                  message = "callback ran",
                })
              end,
            }
        "#},
    )
    .expect("evil.luau");

    let rs_body = indoc! {r#"
        pub fn x() -> &'static str {
            "a \"b\""
        }
    "#};
    sc.file("src/lib.rs", rs_body).expect("src/lib.rs");
    let rs_uri = file_uri(&sc.path().join("src/lib.rs"));

    let mut untrusted_lsp = LspClient::spawn(sc.path(), &sandbox).expect("spawn untrusted lsp");
    let untrusted_diags = untrusted_lsp
        .did_open(&rs_uri, "rust", rs_body)
        .expect("open untrusted");
    untrusted_lsp.shutdown().expect("shutdown untrusted");

    let untrusted_codes: Vec<&str> = untrusted_diags
        .iter()
        .filter_map(|d| d["code"].as_str())
        .collect();
    assert_eq!(
        untrusted_codes,
        vec!["rust/no-escaped-quote"],
        "untrusted workspace must run only built-in rules and skip custom/evil"
    );
    assert!(
        !sc.path().join("marker.txt").exists(),
        "untrusted workspace must never execute proc.run"
    );

    let repo_str = sc.path().display().to_string();
    let trust_out = run_kiban(&sandbox, &["trust", "--dir", &repo_str]).expect("trust");
    assert!(trust_out.status.success());

    let status_out =
        run_kiban(&sandbox, &["trust", "--dir", &repo_str, "--status"]).expect("status");
    assert_eq!(
        String::from_utf8_lossy(&status_out.stdout).trim(),
        "trusted"
    );

    let mut trusted_lsp = LspClient::spawn(sc.path(), &sandbox).expect("spawn trusted lsp");
    let trusted_diags = trusted_lsp
        .did_open(&rs_uri, "rust", rs_body)
        .expect("open trusted");
    trusted_lsp.shutdown().expect("shutdown trusted");

    assert!(
        trusted_diags
            .iter()
            .filter_map(|d| d["code"].as_str())
            .any(|code| code == "custom/evil")
    );
    assert!(sc.path().join("marker.txt").is_file());

    let revoke_out =
        run_kiban(&sandbox, &["trust", "--dir", &repo_str, "--revoke"]).expect("revoke");
    assert!(revoke_out.status.success());
    let revoked_status =
        run_kiban(&sandbox, &["trust", "--dir", &repo_str, "--status"]).expect("revoked status");
    assert_eq!(
        String::from_utf8_lossy(&revoked_status.stdout).trim(),
        "untrusted"
    );
}

#[test]
fn tombi_fixed_root_config_stays_unshadowed_and_ide_setup_is_idempotent() {
    let suite = Suite::new("ide-tombi").expect("suite");
    let sc = suite.scenario("tombi").expect("scenario");
    let sandbox = EnvSandbox::create(sc.path().parent().expect("parent")).expect("sandbox");

    let original_tombi = indoc! {r#"
        toml-version = "v1.0.0"
        [format.rules]
        indent-width = 2
    "#};
    sc.file("tombi.toml", original_tombi).expect("tombi.toml");
    sc.file(
        "kiban.luau",
        indoc! {r#"
            use { "@std/rust" }
            configure "tombi" {
              indent_width = 4,
            }
        "#},
    )
    .expect("kiban.luau");

    let user_tombi_path = sandbox
        .write_config_file("tombi/config.toml", r#"toml-version = "v1.0.0""#)
        .expect("seed user tombi");

    let repo_str = sc.path().display().to_string();
    let check_out = run_kiban(&sandbox, &["check", "--dir", &repo_str]).expect("check");
    assert!(check_out.status.success());

    let cfg_dir = sandbox.cache.join("kiban").join("cfg");
    if cfg_dir.is_dir() {
        let shadowed_tombi: Vec<_> = fs::read_dir(&cfg_dir)
            .expect("read cfg dir")
            .filter_map(Result::ok)
            .filter(|e| e.file_name().to_string_lossy().contains("tombi"))
            .collect();
        assert!(
            shadowed_tombi.is_empty(),
            "kiban must never shadow tombi config in cache: {shadowed_tombi:?}"
        );
    }

    let setup_first =
        run_kiban(&sandbox, &["ide", "setup", "--dir", &repo_str, "--json"]).expect("ide setup");
    assert!(
        setup_first.status.success(),
        "ide setup failed: {}",
        String::from_utf8_lossy(&setup_first.stderr)
    );
    let report: Value = serde_json::from_slice(&setup_first.stdout).expect("parse ide json");
    assert_eq!(report["luau_platform"].as_str(), Some("standard"));

    let types_file = sc.path().join(".kiban").join(".cache").join("types.d.luau");
    let types_body = fs::read_to_string(&types_file).expect("read types.d.luau");
    let required_decls = [
        "declare function configure",
        "declare proc: ProcApi",
        "code: number",
        "stringify:",
    ];
    let missing_decls: Vec<&str> = required_decls
        .into_iter()
        .filter(|decl| !types_body.contains(decl))
        .collect();
    assert!(
        missing_decls.is_empty(),
        "types.d.luau missing expected declarations: {missing_decls:?}"
    );

    let schema_path = PathBuf::from(report["schema_path"].as_str().expect("schema_path"));
    let schema: Value =
        serde_json::from_str(&fs::read_to_string(&schema_path).expect("read schema"))
            .expect("valid json schema");
    assert_eq!(schema["additionalProperties"], Value::Bool(false));
    assert!(schema["properties"]["files"].is_object());
    assert!(schema["properties"]["directories"].is_object());

    let setup_second =
        run_kiban(&sandbox, &["ide", "setup", "--dir", &repo_str]).expect("second ide setup");
    assert!(setup_second.status.success());

    let user_tombi_after = fs::read_to_string(&user_tombi_path).expect("read user tombi");
    assert!(user_tombi_after.contains(r#"toml-version = "v1.0.0""#));
    assert_eq!(
        user_tombi_after.matches(".kiban/baseline.toml").count(),
        2,
        "running ide setup twice must not duplicate baseline schema entry: {user_tombi_after}"
    );
    assert_eq!(
        sc.read("tombi.toml").expect("read repo tombi.toml"),
        original_tombi
    );
}

#[test]
fn lsp_publishes_live_workflow_mise_and_specs_diagnostics() {
    let suite = Suite::new("lsp-native").expect("suite");
    let sc = suite.scenario("native").expect("scenario");
    let sandbox = EnvSandbox::create(sc.path().parent().expect("parent")).expect("sandbox");

    sc.file(
        "kiban.luau",
        indoc! {r#"
            use { "@std/workflows", "@std/mise", "@std/openspec" }
            configure "specs/budget" {
              proposal = 5,
            }
        "#},
    )
    .expect("kiban.luau");

    let wf_body = indoc! {r"
        on: push
        jobs:
          build:
            runs-on: ubuntu-26.04
            steps:
              - uses: actions/checkout@v4
    "};
    let mise_body = indoc! {r#"
        [check]
        run = "mise run lint"
    "#};
    let spec_body = indoc! {r"
        # Change

        one two three four five six seven eight
    "};

    sc.file(".github/workflows/ci.yml", wf_body).expect("wf");
    sc.file("mise-tasks/check.toml", mise_body).expect("mise");
    sc.file("openspec/changes/demo/proposal.md", spec_body)
        .expect("proposal");

    let mut lsp = LspClient::spawn(sc.path(), &sandbox).expect("spawn lsp");

    let wf_uri = file_uri(&sc.path().join(".github/workflows/ci.yml"));
    let wf_diags = lsp.did_open(&wf_uri, "yaml", wf_body).expect("open wf");
    assert!(
        wf_diags
            .iter()
            .any(|d| d["code"].as_str() == Some("workflow/pins")),
        "expected workflow/pins in {wf_diags:?}"
    );

    let mise_uri = file_uri(&sc.path().join("mise-tasks/check.toml"));
    let mise_diags = lsp
        .did_open(&mise_uri, "toml", mise_body)
        .expect("open mise");
    assert!(
        mise_diags
            .iter()
            .any(|d| d["code"].as_str() == Some("mise/no-nested-mise")),
        "expected mise/no-nested-mise in {mise_diags:?}"
    );

    let spec_uri = file_uri(&sc.path().join("openspec/changes/demo/proposal.md"));
    let spec_diags = lsp
        .did_open(&spec_uri, "markdown", spec_body)
        .expect("open spec");
    assert!(
        spec_diags
            .iter()
            .any(|d| d["code"].as_str() == Some("specs/budget")),
        "expected specs/budget in {spec_diags:?}"
    );

    lsp.shutdown().expect("shutdown");
}

#[test]
fn adapter_rule_disable_and_large_stdin_formatting_do_not_deadlock() {
    let suite = Suite::new("adapter-regressions").expect("suite");
    let sc = suite.scenario("repo").expect("scenario");
    let sandbox = EnvSandbox::create(sc.path().parent().expect("parent")).expect("sandbox");

    install_parity_mocks(&sandbox).expect("install mocks");
    sandbox
        .install_executable(
            "shfmt",
            indoc! {r"
                #!/usr/bin/env sh
                sed 's/BAD_TOKEN/GOOD_TOKEN/g'
            "},
        )
        .expect("stub shfmt");

    sc.file(
        "kiban.luau",
        indoc! {r#"
            disable { "typos/spelling" }
            configure "typos" {
              default = {
                ["extend-words"] = {
                  kiban = "kiban",
                },
              },
            }
            tool "shfmt" {
              bin = "shfmt",
              globs = { "**/*.sh" },
            }
        "#},
    )
    .expect("kiban.luau");
    sc.file("README.md", "florb should be suppressed\n")
        .expect("README.md");

    let mut big_script = String::from("#!/usr/bin/env sh");
    big_script.push('\n');
    for _ in 0..4000 {
        big_script.push_str("echo BAD_TOKEN_LINE_PADDING_0123456789");
        big_script.push('\n');
    }
    assert!(big_script.len() > 140_000);
    sc.file("scripts/big.sh", &big_script)
        .expect("scripts/big.sh");

    let repo_str = sc.path().to_string_lossy().into_owned();
    let check_out =
        run_kiban(&sandbox, &["check", "--no-cache", "--dir", &repo_str]).expect("kiban check");
    let check_stdout = String::from_utf8_lossy(&check_out.stdout);
    assert!(
        !check_stdout.contains("typos/spelling"),
        "disabled adapter rule typos/spelling must be suppressed: {check_stdout}"
    );

    let fix_out = run_kiban(&sandbox, &["fix", "--dir", &repo_str]).expect("kiban fix");
    assert!(
        fix_out.status.success(),
        "large-stdin shfmt fix must succeed without deadlocking: stderr={}",
        String::from_utf8_lossy(&fix_out.stderr)
    );
    let updated = sc.read("scripts/big.sh").expect("read updated big.sh");
    let has_good = updated.contains("GOOD_TOKEN");
    let has_bad = updated.contains("BAD_TOKEN");
    assert_eq!(
        (has_good, has_bad),
        (true, false),
        "large-stdin formatted file must be rewritten cleanly"
    );
}
