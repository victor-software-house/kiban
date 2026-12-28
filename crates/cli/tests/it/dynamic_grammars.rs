//! End-to-end tests for dynamic Tree-sitter grammars.
//!
//! Covers shared libraries, SHA-256 checks, ABI checks, custom profiles,
//! inline disables, clones, CLI flags, and `kiban lsp` trust.

use std::{
    fs,
    io::{BufRead as _, BufReader, Error, ErrorKind, Read as _, Result as IoResult, Write as _},
    path::{Path, PathBuf},
    process::{Child, ChildStdin, ChildStdout, Command, ExitCode, Stdio},
};

use indoc::indoc;
use kiban::core::trust::TrustStore;
use serde_json::{Value, json};

use crate::common::{Scenario, Suite, fixture_dir, run_kiban_bin};

const KIBAN_BIN: &str = env!("CARGO_BIN_EXE_kiban");

fn shared_lib_name(stem: &str) -> String {
    if cfg!(target_os = "macos") {
        format!("lib{stem}.dylib")
    } else if cfg!(target_os = "windows") {
        format!("{stem}.dll")
    } else {
        format!("lib{stem}.so")
    }
}

fn compile_fixture(
    out_dir: &Path,
    source_name: &str,
    stem: &str,
    ctor_marker: Option<&Path>,
) -> IoResult<PathBuf> {
    let fdir = fixture_dir("dynamic-grammars");
    let src_path = fdir.join(source_name);
    let out_path = out_dir.join(shared_lib_name(stem));
    let mut cmd = Command::new("cc");
    cmd.arg("-shared")
        .arg("-fPIC")
        .arg("-O1")
        .arg("-I")
        .arg(&fdir);
    if let Some(marker) = ctor_marker {
        let escaped = marker.display().to_string().replace('\\', "\\\\");
        cmd.arg(format!(r#"-DKIBAN_CTOR_MARKER="{escaped}""#));
    }
    let output = cmd.arg(&src_path).arg("-o").arg(&out_path).output()?;
    if !output.status.success() {
        return Err(Error::other(format!(
            "cc failed for {stem}: {}",
            String::from_utf8_lossy(&output.stderr)
        )));
    }
    Ok(out_path)
}

fn read_template(name: &str) -> IoResult<String> {
    let path = fixture_dir("dynamic-grammars").join(name);
    fs::read_to_string(&path)
}

fn sha256_of_file(path: &Path) -> IoResult<String> {
    if let Ok(out) = Command::new("sha256sum").arg(path).output()
        && out.status.success()
        && let Some(hex) = String::from_utf8_lossy(&out.stdout)
            .split_whitespace()
            .next()
    {
        return Ok(hex.to_owned());
    }
    let out = Command::new("shasum")
        .args(["-a", "256"])
        .arg(path)
        .output()?;
    if !out.status.success() {
        return Err(Error::other("shasum failed"));
    }
    String::from_utf8_lossy(&out.stdout)
        .split_whitespace()
        .next()
        .map(ToOwned::to_owned)
        .ok_or_else(|| Error::other("shasum output empty"))
}

fn setup_e2e_sql_repo(suite: &Suite, name: &str) -> IoResult<(Scenario, PathBuf)> {
    let repo = suite
        .scenario(name)
        .map_err(|err| Error::other(err.to_string()))?;
    let grammar_dir = repo
        .dir("vendor-grammars")
        .map_err(|err| Error::other(err.to_string()))?;
    let lib_path = compile_fixture(&grammar_dir, "sql_grammar.c", "tree_sitter_sql", None)?;
    let sha256 = sha256_of_file(&lib_path)?;
    let lib_name = shared_lib_name("tree_sitter_sql");

    let init_luau = read_template("e2e_init.luau")?
        .replace("__LIB_NAME__", &lib_name)
        .replace("__SHA256__", &sha256);
    repo.file(".kiban/init.luau", &init_luau)
        .map_err(|err| Error::other(err.to_string()))?;

    repo.file(
        "queries/a.sql",
        indoc! {"
            -- kiban-disable-next-line sql/select-star -- legacy view
            SELECT * FROM archive_users;
            SELECT id, email, role FROM active_users;
            SELECT id, title, owner FROM active_projects;
            SELECT id, label, status FROM active_tasks;
            SELECT * FROM live_orders;
        "},
    )
    .map_err(|err| Error::other(err.to_string()))?;

    repo.file(
        "queries/b.sql",
        indoc! {"
            SELECT id, email, role FROM active_users;
            SELECT id, title, owner FROM active_projects;
            SELECT id, label, status FROM active_tasks;
        "},
    )
    .map_err(|err| Error::other(err.to_string()))?;

    Ok((repo, grammar_dir))
}

#[test]
fn dynamic_grammar_cli_ast_check_inline_disable_and_clones_work() {
    let suite = Suite::new("dynamic-grammars-e2e-check").expect("suite");
    let (repo, grammar_dir) = setup_e2e_sql_repo(&suite, "sql-repo").expect("setup sql repo");
    let dir_str = repo.path().display().to_string();
    let gdir_str = grammar_dir.display().to_string();
    let sql_path = repo.path().join("queries/a.sql").display().to_string();

    let (ast_code, ast_out, ast_err) = run_kiban_bin(&[
        "ast",
        "--dir",
        &dir_str,
        "--grammar-dir",
        &gdir_str,
        &sql_path,
        "--json",
    ]);
    assert_eq!(ast_code, ExitCode::SUCCESS, "kiban ast stderr={ast_err}");
    let ast_json: Value = serde_json::from_str(&ast_out).expect("ast json");
    assert_eq!(ast_json["lang"].as_str(), Some("sql"));
    let tree_text = ast_json["tree_text"].as_str().expect("tree_text string");
    insta::assert_snapshot!("dynamic_sql_ast_dump", tree_text);

    let (chk_code, chk_out, chk_err) = run_kiban_bin(&[
        "check",
        "--dir",
        &dir_str,
        "--grammar-dir",
        &gdir_str,
        "--no-cache",
        "--json",
    ]);
    assert_eq!(
        chk_code,
        ExitCode::FAILURE,
        "expected sql/select-star error on line 6; stderr={chk_err}"
    );
    let report: Value = serde_json::from_str(&chk_out).expect("check json");
    let diags = report["diagnostics"].as_array().expect("diagnostics array");
    let star_lines: Vec<u64> = diags
        .iter()
        .filter(|d| d["rule_id"].as_str() == Some("sql/select-star"))
        .filter_map(|d| d["span"]["line"].as_u64())
        .collect();
    assert_eq!(
        star_lines,
        vec![6],
        "line 2 must be muted by `-- kiban-disable-next-line`, leaving only line 6: {diags:?}"
    );
    assert!(
        diags
            .iter()
            .any(|d| d["rule_id"].as_str() == Some("duplicates")),
        "dynamic SQL grammar profile must trigger clone detection across a.sql and b.sql: {diags:?}"
    );
}

#[test]
fn dynamic_grammar_cli_search_and_disable_flag_work() {
    let suite = Suite::new("dynamic-grammars-e2e-search").expect("suite");
    let (repo, grammar_dir) = setup_e2e_sql_repo(&suite, "sql-repo").expect("setup sql repo");
    let dir_str = repo.path().display().to_string();
    let gdir_str = grammar_dir.display().to_string();

    let (search_code, search_out, search_err) = run_kiban_bin(&[
        "search",
        "--dir",
        &dir_str,
        "--grammar-dir",
        &gdir_str,
        "--lang",
        "sql",
        "--pattern",
        "SELECT * FROM $TBL;",
        "--json",
    ]);
    assert_eq!(
        search_code,
        ExitCode::SUCCESS,
        "kiban search stderr={search_err}"
    );
    let search_json: Value = serde_json::from_str(&search_out).expect("search json");
    let hits = search_json["hits"].as_array().expect("search hits");
    assert_eq!(hits.len(), 1, "expected matches in queries/a.sql: {hits:?}");
    assert_eq!(
        hits[0]["matches"].as_array().map(Vec::len),
        Some(2),
        "expected both SELECT * statements matched: {hits:?}"
    );

    let (off_code, off_out, off_err) = run_kiban_bin(&[
        "check",
        "--dir",
        &dir_str,
        "--grammar-dir",
        &gdir_str,
        "--no-dynamic-grammars",
        "--no-cache",
        "--json",
    ]);
    assert_eq!(
        off_code,
        ExitCode::SUCCESS,
        "--no-dynamic-grammars must skip dynamic SQL rules; stderr={off_err}, out={off_out}"
    );
    let off_json: Value = serde_json::from_str(&off_out).expect("off check json");
    assert_eq!(
        off_json["diagnostics"].as_array().map(Vec::len),
        Some(0),
        "no dynamic diagnostics when disabled: {off_json}"
    );
}

#[test]
fn dynamic_grammar_missing_flag_override_and_bad_abi_diagnostics() {
    let suite = Suite::new("dynamic-grammars-errors").expect("suite");
    let repo = suite.scenario("missing-and-abi").expect("scenario");
    let bad_dir = repo.dir("bad-libs").expect("bad-libs dir");
    let bad_abi_path =
        compile_fixture(&bad_dir, "bad_abi.c", "bad_abi", None).expect("compile bad_abi");

    let init_luau = read_template("missing_init.luau")
        .expect("read missing_init.luau")
        .replace(
            "__BAD_ABI_PATH__",
            &bad_abi_path.display().to_string().replace('\\', "/"),
        );
    repo.file(".kiban/init.luau", &init_luau)
        .expect("init.luau");
    repo.file("src/lib.rs", "pub fn ok() -> u32 { 1 }\n")
        .expect("src/lib.rs");

    let dir_str = repo.path().display().to_string();
    let (code, stdout, stderr) =
        run_kiban_bin(&["check", "--dir", &dir_str, "--no-cache", "--json"]);
    assert_eq!(
        code,
        ExitCode::FAILURE,
        "bad ABI with on_abi_mismatch=error must fail; stderr={stderr}"
    );
    let json: Value = serde_json::from_str(&stdout).expect("json");
    let diags = json["diagnostics"].as_array().expect("diagnostics");
    assert!(
        diags.iter().any(|d| {
            d["rule_id"].as_str() == Some("kiban/dynamic-grammar-abi")
                && d["severity"].as_str() == Some("error")
        }),
        "expected ABI error diagnostic: {diags:?}"
    );
    assert!(
        diags.iter().any(|d| {
            d["rule_id"].as_str() == Some("kiban/dynamic-grammar-missing")
                && d["severity"].as_str() == Some("warn")
        }),
        "expected missing grammar warning: {diags:?}"
    );

    let env_out = Command::new(KIBAN_BIN)
        .args(["check", "--dir", &dir_str, "--no-cache", "--json"])
        .env("KIBAN_ON_MISSING_GRAMMAR", "error")
        .output()
        .expect("run kiban check with KIBAN_ON_MISSING_GRAMMAR");
    let env_json: Value = serde_json::from_slice(&env_out.stdout).expect("env json");
    let env_diags = env_json["diagnostics"].as_array().expect("env diagnostics");
    assert!(
        env_diags.iter().any(|d| {
            d["rule_id"].as_str() == Some("kiban/dynamic-grammar-missing")
                && d["severity"].as_str() == Some("error")
        }),
        "KIBAN_ON_MISSING_GRAMMAR=error must escalate missing warning: {env_diags:?}"
    );

    let cli_wins_out = Command::new(KIBAN_BIN)
        .args([
            "check",
            "--dir",
            &dir_str,
            "--on-missing-grammar",
            "ignore",
            "--no-cache",
            "--json",
        ])
        .env("KIBAN_ON_MISSING_GRAMMAR", "error")
        .output()
        .expect("run kiban check with flag beating env");
    let cli_wins_json: Value = serde_json::from_slice(&cli_wins_out.stdout).expect("cli wins json");
    let cli_wins_diags = cli_wins_json["diagnostics"]
        .as_array()
        .expect("cli wins diagnostics");
    assert!(
        !cli_wins_diags
            .iter()
            .any(|d| d["rule_id"].as_str() == Some("kiban/dynamic-grammar-missing")),
        "--on-missing-grammar ignore must override KIBAN_ON_MISSING_GRAMMAR=error: {cli_wins_diags:?}"
    );
}

#[test]
fn kiban_lsp_blocks_dynamic_grammar_loads_until_kiban_trust_runs() {
    let suite = Suite::new("dynamic-grammars-lsp-trust").expect("suite");
    let repo = suite.scenario("untrusted").expect("scenario");
    let xdg_state = repo.dir(".xdg-state").expect("xdg state dir");
    let ctor_marker = repo.path().join(".ctor-marker.txt");
    let lib_dir = repo.dir("libs").expect("libs dir");
    let lib_path = compile_fixture(
        &lib_dir,
        "sql_grammar.c",
        "tree_sitter_sql",
        Some(&ctor_marker),
    )
    .expect("compile sql_grammar");

    let init_luau = read_template("lsp_init.luau")
        .expect("read lsp_init.luau")
        .replace(
            "__SQL_LIB_PATH__",
            &lib_path.display().to_string().replace('\\', "/"),
        );
    repo.file(".kiban/init.luau", &init_luau)
        .expect("init.luau");
    let sql_text = "SELECT * FROM users;\n";
    repo.file("query.sql", sql_text).expect("query.sql");

    let mut untrusted_lsp = spawn_lsp(repo.path(), &xdg_state).expect("spawn untrusted lsp");
    let doc_uri = format!("file://{}", repo.path().join("query.sql").display());
    untrusted_lsp
        .notify(
            "textDocument/didOpen",
            &json!({
                "textDocument": {
                    "uri": doc_uri,
                    "languageId": "sql",
                    "version": 1,
                    "text": sql_text
                }
            }),
        )
        .expect("didOpen untrusted");
    let untrusted_diags = untrusted_lsp
        .wait_for_diagnostics(&doc_uri)
        .expect("read untrusted diagnostics");
    untrusted_lsp.shutdown().expect("shutdown untrusted lsp");

    assert!(
        !ctor_marker.exists(),
        "untrusted kiban lsp must execute ZERO dlopen calls"
    );
    assert!(
        untrusted_diags
            .iter()
            .any(|d| d["code"].as_str() == Some("kiban/dynamic-grammar-untrusted")),
        "untrusted kiban lsp must report trust-required warning: {untrusted_diags:?}"
    );

    let trust_file = xdg_state.join("kiban").join("trust.json");
    let mut store = TrustStore::new();
    store.trust(repo.path());
    store.save(&trust_file).expect("save trust store");

    let mut trusted_lsp = spawn_lsp(repo.path(), &xdg_state).expect("spawn trusted lsp");
    trusted_lsp
        .notify(
            "textDocument/didOpen",
            &json!({
                "textDocument": {
                    "uri": doc_uri,
                    "languageId": "sql",
                    "version": 1,
                    "text": sql_text
                }
            }),
        )
        .expect("didOpen trusted");
    let trusted_diags = trusted_lsp
        .wait_for_diagnostics(&doc_uri)
        .expect("read trusted diagnostics");
    trusted_lsp.shutdown().expect("shutdown trusted lsp");

    assert!(
        ctor_marker.exists(),
        "trusted kiban lsp must load the configured dynamic grammar"
    );
    assert!(
        trusted_diags
            .iter()
            .any(|d| d["code"].as_str() == Some("sql/select-star")),
        "trusted kiban lsp must emit dynamic SQL rule diagnostic: {trusted_diags:?}"
    );
}

struct MiniLspClient {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    next_id: i64,
}

fn spawn_lsp(repo_root: &Path, xdg_state: &Path) -> IoResult<MiniLspClient> {
    let mut cmd = Command::new(KIBAN_BIN);
    cmd.args(["lsp", "--dir", &repo_root.display().to_string()])
        .env("XDG_STATE_HOME", xdg_state)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd.spawn()?;
    let stdin = child
        .stdin
        .take()
        .ok_or_else(|| Error::other("missing stdin"))?;
    let stdout = BufReader::new(
        child
            .stdout
            .take()
            .ok_or_else(|| Error::other("missing stdout"))?,
    );
    let mut client = MiniLspClient {
        child,
        stdin,
        stdout,
        next_id: 1,
    };
    let root_uri = format!("file://{}", repo_root.display());
    let _ = client.request(
        "initialize",
        &json!({
            "capabilities": {},
            "workspaceFolders": [{ "uri": root_uri, "name": "repo" }]
        }),
    )?;
    client.notify("initialized", &json!({}))?;
    Ok(client)
}

impl MiniLspClient {
    fn send(&mut self, msg: &Value) -> IoResult<()> {
        let payload = serde_json::to_string(msg).map_err(Error::other)?;
        let mut header = format!("Content-Length: {}\r\n\r\n", payload.len()).into_bytes();
        header.extend_from_slice(payload.as_bytes());
        self.stdin.write_all(&header)?;
        self.stdin.flush()
    }

    fn read_msg(&mut self) -> IoResult<Value> {
        let mut content_len: Option<usize> = None;
        loop {
            let mut line = String::new();
            let n = self.stdout.read_line(&mut line)?;
            if n == 0 {
                return Err(Error::new(ErrorKind::UnexpectedEof, "EOF reading LSP"));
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

    fn request(&mut self, method: &str, params: &Value) -> IoResult<Value> {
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

    fn notify(&mut self, method: &str, params: &Value) -> IoResult<()> {
        self.send(&json!({ "jsonrpc": "2.0", "method": method, "params": params }))
    }

    fn wait_for_diagnostics(&mut self, uri: &str) -> IoResult<Vec<Value>> {
        loop {
            let msg = self.read_msg()?;
            if msg.get("method").and_then(Value::as_str) == Some("textDocument/publishDiagnostics")
                && msg["params"]["uri"].as_str() == Some(uri)
            {
                return Ok(msg["params"]["diagnostics"]
                    .as_array()
                    .cloned()
                    .unwrap_or_default());
            }
        }
    }

    fn shutdown(mut self) -> IoResult<()> {
        let _ = self.request("shutdown", &Value::Null)?;
        let _ = self.notify("exit", &Value::Null);
        let _ = self.child.wait();
        Ok(())
    }
}
