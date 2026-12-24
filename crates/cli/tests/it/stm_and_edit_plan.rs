//! Tests for search, rewrite, dry-run diffs, and LSP resolve.

use std::fs;
use std::io::{self, BufRead, BufReader, Error as IoError, ErrorKind, Read, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

use indoc::indoc;
use kiban_core::plan::{DEFAULT_FIX_MIN_CONFIDENCE, EditPlan};
use serde_json::{Value, json};

use crate::common::Suite;

const KIBAN_BIN: &str = env!("CARGO_BIN_EXE_kiban");

#[test]
fn search_and_rewrite_dry_run_and_apply_with_auto_parens() {
    let suite = Suite::new("s4-stm-cli").expect("create suite");
    let repo = suite.scenario("repo").expect("create scenario");
    let cache = suite.scenario("cache").expect("cache dir");
    let cache_home = cache.path().to_str().expect("utf8 cache");
    let root_str = repo.path().to_str().expect("utf8 root");

    let original = indoc! {r"
        pub fn compute(a: i32, b: i32, count: i32) -> i32 {
            let x = double(a + b);
            let y = double(count);
            x + y
        }
    "};
    repo.file("src/calc.rs", original).expect("write calc.rs");
    repo.file("src/other.rs", "pub fn noop() -> i32 { 1 }\n")
        .expect("write other.rs");

    // 1. `kiban search` skips unrelated file via index prefilter and matches 2
    //    calls.
    let search_out = Command::new(KIBAN_BIN)
        .env("XDG_CACHE_HOME", cache_home)
        .args([
            "search",
            "--dir",
            root_str,
            "--lang",
            "rust",
            "--pattern",
            "double($X)",
            "--json",
        ])
        .output()
        .expect("run kiban search");
    assert!(
        search_out.status.success(),
        "search failed: {}",
        String::from_utf8_lossy(&search_out.stderr)
    );
    let search_json: Value = serde_json::from_slice(&search_out.stdout).expect("valid json");
    assert_eq!(
        search_json["files_skipped_by_index"].as_u64(),
        Some(1),
        "other.rs skipped by index prefilter: {search_json}"
    );
    assert_eq!(
        search_json["hits"][0]["matches"].as_array().map(Vec::len),
        Some(2),
        "both double() calls matched: {search_json}"
    );

    // 2. `kiban rewrite --dry-run` emits unified diff without modifying disk.
    let dry_out = Command::new(KIBAN_BIN)
        .env("XDG_CACHE_HOME", cache_home)
        .args([
            "rewrite",
            "--dir",
            root_str,
            "--lang",
            "rust",
            "--pattern",
            "double($X)",
            "--replace",
            "$X * 2",
            "--dry-run",
            "--json",
        ])
        .output()
        .expect("run dry rewrite");
    assert!(dry_out.status.success(), "dry rewrite succeeds");
    let plan: Value = serde_json::from_slice(&dry_out.stdout).expect("valid plan json");
    assert_eq!(plan["files"].as_array().map(Vec::len), Some(1));
    assert_eq!(
        fs::read_to_string(repo.path().join("src/calc.rs")).expect("read calc"),
        original,
        "dry-run must not modify file on disk"
    );

    // 3. `kiban rewrite` writes safe auto-parenthesized edits atomically.
    let apply_out = Command::new(KIBAN_BIN)
        .env("XDG_CACHE_HOME", cache_home)
        .args([
            "rewrite",
            "--dir",
            root_str,
            "--lang",
            "rust",
            "--pattern",
            "double($X)",
            "--replace",
            "$X * 2",
        ])
        .output()
        .expect("run apply rewrite");
    assert!(apply_out.status.success(), "apply rewrite succeeds");
    let updated = fs::read_to_string(repo.path().join("src/calc.rs")).expect("read updated");
    assert_eq!(
        updated,
        indoc! {r"
            pub fn compute(a: i32, b: i32, count: i32) -> i32 {
                let x = (a + b) * 2;
                let y = count * 2;
                x + y
            }
        "},
        "auto-parens wraps a + b and skips extra parens on count"
    );
}

#[test]
fn search_text_output_and_invalid_confidence_exit_two() {
    let suite = Suite::new("s4-search-text").expect("create suite");
    let repo = suite.scenario("repo").expect("create scenario");
    let cache = suite.scenario("cache").expect("cache dir");
    let cache_home = cache.path().to_str().expect("utf8 cache");
    let root_str = repo.path().to_str().expect("utf8 root");

    repo.file(
        "src/calc.rs",
        indoc! {r"
            pub fn compute(a: i32, b: i32, count: i32) -> i32 {
                let x = double(a + b);
                let y = double(count);
                x + y
            }
        "},
    )
    .expect("write calc.rs");

    let search_text = Command::new(KIBAN_BIN)
        .env("XDG_CACHE_HOME", cache_home)
        .args([
            "search",
            "--dir",
            root_str,
            "--lang",
            "rust",
            "--pattern",
            "double($X)",
        ])
        .output()
        .expect("run text kiban search");
    assert!(search_text.status.success(), "text search succeeds");
    assert_eq!(
        String::from_utf8_lossy(&search_text.stdout),
        indoc! {"
            src/calc.rs:2:13
            src/calc.rs:3:13
        "}
    );

    let bad_conf = Command::new(KIBAN_BIN)
        .env("XDG_CACHE_HOME", cache_home)
        .args([
            "rewrite",
            "--dir",
            root_str,
            "--lang",
            "rust",
            "--pattern",
            "double($X)",
            "--replace",
            "$X * 2",
            "--min-confidence",
            "1.5",
        ])
        .output()
        .expect("run bad confidence rewrite");
    assert_eq!(
        bad_conf.status.code(),
        Some(2),
        "invalid confidence exits 2"
    );
}

#[test]
fn check_fix_dry_run_prints_edit_plan_without_touching_disk() {
    let suite = Suite::new("s4-check-dry-run").expect("create suite");
    let repo = suite.scenario("repo").expect("create scenario");
    let root_str = repo.path().to_str().expect("utf8 root");

    repo.file("kiban.luau", r#"use { "@std/rust-workspace" }"#)
        .expect("write config");
    let original = indoc! {r#"
        pub fn msg() -> &'static str {
            "say \"hi\""
        }
    "#};
    repo.file("src/lib.rs", original).expect("write lib.rs");

    let dry_out = Command::new(KIBAN_BIN)
        .args(["check", "--dir", root_str, "--fix", "--dry-run", "--json"])
        .output()
        .expect("run check --fix --dry-run");
    assert!(
        dry_out.status.success(),
        "check --fix --dry-run failed: {}",
        String::from_utf8_lossy(&dry_out.stderr)
    );
    let plan: Value = serde_json::from_slice(&dry_out.stdout).expect("valid EditPlan json");
    assert_eq!(
        plan["files"].as_array().map(Vec::len),
        Some(1),
        "EditPlan includes src/lib.rs: {plan}"
    );
    assert_eq!(
        fs::read_to_string(repo.path().join("src/lib.rs")).expect("read lib.rs"),
        original,
        "--fix --dry-run must leave file bytes untouched on disk"
    );

    // `kiban fix --dry-run` previews formatter diffs without touching disk.
    let fix_dry = Command::new(KIBAN_BIN)
        .args(["fix", "--dir", root_str, "--dry-run", "--json"])
        .output()
        .expect("run kiban fix --dry-run");
    assert!(fix_dry.status.success(), "fix --dry-run succeeds");
    let fix_plan: Value = serde_json::from_slice(&fix_dry.stdout).expect("valid fix plan json");
    assert_eq!(fix_plan["id"].as_str(), Some("kiban/fix"));
    let bad_fix = Command::new(KIBAN_BIN)
        .args(["fix", "--dir", root_str, "--min-confidence", "1.5"])
        .output()
        .expect("run bad fix");
    assert_eq!(bad_fix.status.code(), Some(2), "fix rejects confidence > 1");
    let bad_check = Command::new(KIBAN_BIN)
        .args([
            "check",
            "--dir",
            root_str,
            "--fix",
            "--min-confidence",
            "1.5",
        ])
        .output()
        .expect("run bad check");
    assert_eq!(
        bad_check.status.code(),
        Some(2),
        "check rejects confidence > 1"
    );

    // Check hash-mismatch abort, low-confidence skip, and atomic writes.
    let mut typed_plan: EditPlan = serde_json::from_value(plan).expect("deserialize EditPlan");
    typed_plan.confidence = 0.80;
    let low = typed_plan
        .apply_atomic(repo.path(), DEFAULT_FIX_MIN_CONFIDENCE)
        .expect("low confidence skips cleanly");
    assert!(low.skipped_low_confidence, "below confidence floor skipped");
    assert_eq!(low.files_modified, 0, "zero files written below floor");
    typed_plan.confidence = 1.0;

    let concurrent = "pub fn msg() -> &'static str { \"changed\" }\n";
    repo.file("src/lib.rs", concurrent)
        .expect("simulate concurrent edit");
    let mismatch = typed_plan.apply_atomic(repo.path(), DEFAULT_FIX_MIN_CONFIDENCE);
    assert!(mismatch.is_err(), "stale content hash must abort apply");
    assert_eq!(
        fs::read_to_string(repo.path().join("src/lib.rs")).expect("read after abort"),
        concurrent,
        "concurrent edit must stay untouched on hash mismatch"
    );

    repo.file("src/lib.rs", original).expect("restore original");
    let applied = typed_plan
        .apply_atomic(repo.path(), DEFAULT_FIX_MIN_CONFIDENCE)
        .expect("apply verified edit plan");
    assert_eq!(applied.files_modified, 1, "one file modified");
    assert_eq!(applied.edits_applied, 1, "one edit applied");
}

struct ResolveLspClient {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    next_id: i64,
}

impl ResolveLspClient {
    fn spawn(repo_root: &Path) -> io::Result<Self> {
        let mut child = Command::new(KIBAN_BIN)
            .args(["lsp", "--dir", &repo_root.display().to_string()])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| IoError::other("missing stdin"))?;
        let stdout = BufReader::new(
            child
                .stdout
                .take()
                .ok_or_else(|| IoError::other("missing stdout"))?,
        );
        let mut client = Self {
            child,
            stdin,
            stdout,
            next_id: 1,
        };
        let root_uri = format!("file://{}", repo_root.display());
        let init = client.request(
            "initialize",
            &json!({
                "capabilities": {},
                "workspaceFolders": [{ "uri": root_uri, "name": "repo" }]
            }),
        )?;
        if init["result"]["capabilities"]["codeActionProvider"]["resolveProvider"] != json!(true) {
            return Err(IoError::other(format!(
                "expected resolveProvider=true in {init}"
            )));
        }
        client.notify("initialized", &json!({}))?;
        Ok(client)
    }

    fn send(&mut self, msg: &Value) -> io::Result<()> {
        let body = serde_json::to_string(msg)?;
        write!(self.stdin, "Content-Length: {}\r\n\r\n{}", body.len(), body)?;
        self.stdin.flush()
    }

    fn read_msg(&mut self) -> io::Result<Value> {
        let mut len = 0usize;
        loop {
            let mut line = String::new();
            if self.stdout.read_line(&mut line)? == 0 {
                return Err(IoError::new(ErrorKind::UnexpectedEof, "eof"));
            }
            if line == "\r\n" || line == "\n" {
                break;
            }
            if let Some(rest) = line.strip_prefix("Content-Length:") {
                len = rest.trim().parse().unwrap_or(0);
            }
        }
        let mut buf = vec![0u8; len];
        self.stdout.read_exact(&mut buf)?;
        serde_json::from_slice(&buf).map_err(IoError::other)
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

    fn shutdown(mut self) {
        let _ = self.request("shutdown", &json!(null));
        let _ = self.notify("exit", &json!(null));
        let _ = self.child.wait();
    }
}

#[test]
fn lsp_code_action_returns_lazy_stub_resolves_workspace_edit_and_rejects_stale_hash() {
    let suite = Suite::new("s4-lsp-resolve").expect("create suite");
    let repo = suite.scenario("repo").expect("create scenario");
    repo.file("kiban.luau", r#"use { "@std/rust-workspace" }"#)
        .expect("write config");
    let text = indoc! {r#"
        pub fn msg() -> &'static str {
            "say \"hi\""
        }
    "#};
    repo.file("src/lib.rs", text).expect("write lib.rs");

    let mut lsp = ResolveLspClient::spawn(repo.path()).expect("spawn lsp");
    let uri = format!("file://{}/src/lib.rs", repo.path().display());
    lsp.notify(
        "textDocument/didOpen",
        &json!({
            "textDocument": { "uri": uri, "languageId": "rust", "version": 1, "text": text }
        }),
    )
    .expect("didOpen");

    let actions_resp = lsp
        .request(
            "textDocument/codeAction",
            &json!({
                "textDocument": { "uri": uri },
                "range": { "start": { "line": 1, "character": 0 }, "end": { "line": 1, "character": 25 } },
                "context": { "diagnostics": [] }
            }),
        )
        .expect("codeAction");
    let stub = actions_resp["result"][0].clone();
    assert!(
        stub.get("edit").is_none(),
        "phase 1 codeAction must return lazy stub without edit: {stub}"
    );
    assert!(
        stub.get("data").is_some(),
        "phase 1 codeAction must attach resolve data: {stub}"
    );

    // Phase 2 resolve succeeds while buffer hash matches.
    let resolved = lsp
        .request("codeAction/resolve", &stub)
        .expect("codeAction/resolve");
    assert!(
        resolved["result"]["edit"]["changes"][&uri].is_array(),
        "codeAction/resolve must populate WorkspaceEdit: {resolved}"
    );

    // Mutate buffer, then re-resolve stale stub -> clean no-op with edit
    // omitted.
    lsp.notify(
        "textDocument/didChange",
        &json!({
            "textDocument": { "uri": uri, "version": 2 },
            "contentChanges": [{ "text": "pub fn msg() -> &'static str { \"ok\" }\n" }]
        }),
    )
    .expect("didChange");
    let stale = lsp
        .request("codeAction/resolve", &stub)
        .expect("stale resolve");
    assert!(
        stale["result"].get("edit").is_none(),
        "stale buffer hash must return no-op without WorkspaceEdit: {stale}"
    );

    lsp.shutdown();
}
