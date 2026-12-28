use std::{
    io::{self, BufRead, BufReader, Error, ErrorKind, Read, Write},
    path::Path,
    process::{Child, ChildStdin, ChildStdout, Command, ExitCode, Stdio},
};
#[cfg(unix)]
use std::{os::unix::net::UnixListener, thread};

use indoc::indoc;
#[cfg(unix)]
use kiban_lsp_client::transport::{read_framed_json, write_framed_json};
use rstest::rstest;
use serde_json::{Value, json};

use crate::common::{Suite, run_kiban_bin};

const KIBAN_BIN: &str = env!("CARGO_BIN_EXE_kiban");

#[test]
fn extract_file_cli_dry_run_default_and_apply_compiles_with_rustc() {
    let suite = Suite::new("f2-rust-compile").expect("suite");
    let repo = suite.scenario("repo").expect("scenario");
    repo.file(
        "kiban.luau",
        indoc! {r#"
            use { "@std/rust" }
            repo { default_branch = "main" }
        "#},
    )
    .expect("kiban.luau");
    repo.file(
        "src/lib.rs",
        indoc! {"
            mod alpha;
            pub use alpha::run;
        "},
    )
    .expect("lib.rs");
    let alpha_orig = indoc! {"
        use std::collections::BTreeSet;
        use std::path::Path;

        /// Counts path length inside a set.
        fn count_path(p: &Path) -> usize {
            let mut seen = BTreeSet::new();
            seen.insert(p.to_string_lossy().len());
            seen.len()
        }

        pub fn run(p: &Path) -> usize {
            count_path(p) + p.as_os_str().len()
        }
    "};
    repo.file("src/alpha.rs", alpha_orig).expect("alpha.rs");

    let dir_str = repo.path().display().to_string();
    // Dry-run is default. It prints a diff and makes no disk writes.
    let (dry_code, dry_out, dry_err) = run_kiban_bin(&[
        "refactor",
        "extract-file",
        "--dir",
        &dir_str,
        "--source",
        "src/alpha.rs",
        "--symbol",
        "count_path",
        "--target",
        "src/beta.rs",
    ]);
    assert_eq!(dry_code, ExitCode::SUCCESS, "dry-run stderr={dry_err}");
    assert!(
        !repo.path().join("src/beta.rs").exists(),
        "dry-run default must not create target file"
    );
    assert_eq!(
        repo.read("src/alpha.rs").expect("read alpha"),
        alpha_orig,
        "dry-run default must leave source untouched"
    );
    insta::assert_snapshot!("extract_file_rust_dry_run_diff", dry_out);

    // Apply writes src/alpha.rs, src/beta.rs, and src/lib.rs.
    let (apply_code, apply_out, apply_err) = run_kiban_bin(&[
        "refactor",
        "extract-file",
        "--dir",
        &dir_str,
        "--source",
        "src/alpha.rs",
        "--symbol",
        "count_path",
        "--target",
        "src/beta.rs",
        "--apply",
        "--json",
    ]);
    assert_eq!(apply_code, ExitCode::SUCCESS, "apply stderr={apply_err}");
    let parsed: Value = serde_json::from_str(&apply_out).expect("parse json");
    assert_eq!(parsed["applied"].as_bool(), Some(true));
    assert_eq!(parsed["applicable"].as_bool(), Some(true));
    assert_eq!(
        parsed["edit_plan"]["evidence"].as_str(),
        Some("tree-sitter")
    );
    assert!(repo.path().join("src/beta.rs").is_file());

    // Check that the emitted Rust files compile with rustc.
    let out_rlib = repo.path().join("libdemo.rlib");
    let rustc_out = Command::new("rustc")
        .args([
            "--edition=2024",
            "--crate-type=lib",
            "--crate-name=demo",
            "-o",
        ])
        .arg(&out_rlib)
        .arg(repo.path().join("src/lib.rs"))
        .output()
        .expect("run rustc");
    assert!(
        rustc_out.status.success(),
        "emitted Rust edits failed to compile: {}",
        String::from_utf8_lossy(&rustc_out.stderr)
    );
}

#[rstest]
#[case::preserve_default(&[], true)]
#[case::skip_headers(&["--no-preserve-headers"], false)]
fn extract_file_cli_header_flags_control_go_headers(
    #[case] extra_flags: &[&str],
    #[case] expect_header: bool,
) {
    let suite = Suite::new("f2-go-headers").expect("suite");
    let repo = suite.scenario("repo").expect("scenario");
    repo.file("kiban.luau", r#"repo { default_branch = "main" }"#)
        .expect("kiban.luau");
    repo.file(
        "pkg/reader.go",
        indoc! {r#"
            // SPDX-License-Identifier: MIT
            // Copyright 2026 Demo

            //go:build linux

            package pkg

            import "os"

            func ReadBytes(p string) []byte {
            	b, _ := os.ReadFile(p)
            	return b
            }

            func Ping() string {
            	return "ok"
            }
        "#},
    )
    .expect("reader.go");

    let dir_str = repo.path().display().to_string();
    let mut args = vec![
        "refactor",
        "extract-file",
        "--dir",
        &dir_str,
        "--source",
        "pkg/reader.go",
        "--symbol",
        "ReadBytes",
        "--target",
        "pkg/io.go",
        "--apply",
    ];
    args.extend_from_slice(extra_flags);

    let (code, _, stderr) = run_kiban_bin(&args);
    assert_eq!(code, ExitCode::SUCCESS, "stderr={stderr}");
    let target = repo.read("pkg/io.go").expect("read target");
    let expected = if expect_header {
        indoc! {r#"
            // SPDX-License-Identifier: MIT
            // Copyright 2026 Demo

            //go:build linux

            package pkg

            import "os"

            func ReadBytes(p string) []byte {
            	b, _ := os.ReadFile(p)
            	return b
            }
        "#}
    } else {
        indoc! {r#"
            package pkg

            import "os"

            func ReadBytes(p string) []byte {
            	b, _ := os.ReadFile(p)
            	return b
            }
        "#}
    };
    assert_eq!(target, expected, "target Go file content mismatch");
}

#[test]
fn extract_file_cli_blocks_layer_violation_and_allows_under_warn_mode() {
    let suite = Suite::new("f2-boundaries").expect("suite");
    let repo = suite.scenario("repo").expect("scenario");
    repo.file(
        "kiban.luau",
        indoc! {r#"
            repo { default_branch = "main" }
            configure "architecture" {
              layers = {
                {
                  name = "app-layers",
                  layers = { "src/cli", "src/core" },
                  because = "core must not import cli",
                },
              },
            }
        "#},
    )
    .expect("kiban.luau");
    repo.file(
        "src/cli/banner.ts",
        r#"export function banner(): string { return "hi"; }"#,
    )
    .expect("banner.ts");
    repo.file(
        "src/cli/cmd.ts",
        indoc! {r#"
            import { banner } from "./banner";

            export function runBanner(): string {
              return banner();
            }

            export function version(): number {
              return 1;
            }
        "#},
    )
    .expect("cmd.ts");
    repo.file("src/core/model.ts", "export const VERSION = 1;\n")
        .expect("model.ts");

    let dir_str = repo.path().display().to_string();
    // Default enforce_boundaries = "error" must block and exit 1.
    let (err_code, err_out, _err_stderr) = run_kiban_bin(&[
        "refactor",
        "extract-file",
        "--dir",
        &dir_str,
        "--source",
        "src/cli/cmd.ts",
        "--symbol",
        "runBanner",
        "--target",
        "src/core/moved.ts",
        "--json",
    ]);
    assert_eq!(err_code, ExitCode::FAILURE, "broken layer move must fail");
    let blocked: Value = serde_json::from_str(&err_out).expect("blocked json");
    assert_eq!(blocked["applicable"].as_bool(), Some(false));
    assert_eq!(
        blocked["boundary_violations"][0]["rule_id"].as_str(),
        Some("arch/layer")
    );
    assert_eq!(
        blocked["blocked_reason"].as_str(),
        Some(
            r#"blocked by architecture rule(s): [arch/layer] layer contract "app-layers" forbids src/core/moved.ts importing src/cli/banner.ts"#
        )
    );
    assert!(blocked["edit_plan"].is_null());

    // --allow-boundary-violation lowers the error to a warning.
    let (warn_code, warn_out, warn_stderr) = run_kiban_bin(&[
        "refactor",
        "extract-file",
        "--dir",
        &dir_str,
        "--source",
        "src/cli/cmd.ts",
        "--symbol",
        "runBanner",
        "--target",
        "src/core/moved.ts",
        "--allow-boundary-violation",
        "--json",
    ]);
    assert_eq!(warn_code, ExitCode::SUCCESS, "warn stderr={warn_stderr}");
    let warned: Value = serde_json::from_str(&warn_out).expect("warn json");
    assert_eq!(warned["applicable"].as_bool(), Some(true));
    assert_eq!(
        warned["warnings"],
        json!([
            r#"[arch/layer] layer contract "app-layers" forbids src/core/moved.ts importing src/cli/banner.ts"#
        ])
    );
    assert!(
        !warned["edit_plan"].is_null(),
        "warn mode must emit EditPlan: {warned}"
    );
}

#[cfg(unix)]
#[test]
fn extract_file_raises_confidence_with_active_lsp_bridge() {
    let suite = Suite::new("f2-lsp-confidence").expect("suite");
    let repo = suite.scenario("repo").expect("scenario");

    let sock_path = repo.path().join("mock-lsp.sock");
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
                "textDocument/references" => json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": []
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
    repo.file("src/lib.rs", "mod alpha;\n").expect("lib.rs");
    repo.file(
        "src/alpha.rs",
        indoc! {"
            pub fn moved_fn() -> i32 { 1 }
            pub fn kept_fn() -> i32 { 2 }
        "},
    )
    .expect("alpha.rs");

    let dir_str = repo.path().display().to_string();
    let (code, stdout, stderr) = run_kiban_bin(&[
        "refactor",
        "extract-file",
        "--dir",
        &dir_str,
        "--source",
        "src/alpha.rs",
        "--symbol",
        "moved_fn",
        "--target",
        "src/beta.rs",
        "--lsp",
        "--json",
    ]);
    assert_eq!(code, ExitCode::SUCCESS, "stderr={stderr}");
    let parsed: Value = serde_json::from_str(&stdout).expect("json");
    assert_eq!(parsed["lsp_verified"].as_bool(), Some(true));
    assert_eq!(
        parsed["edit_plan"]["evidence"].as_str(),
        Some("tree-sitter+lsp")
    );
    let conf = parsed["edit_plan"]["confidence"].as_f64().unwrap_or(0.0);
    assert!(
        conf > 0.9,
        "LSP-verified confidence must exceed offline 0.85, got {conf}"
    );
    let _ = server.join();
}

struct ExtractLspClient {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    next_id: i64,
}

impl ExtractLspClient {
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
            .ok_or_else(|| Error::other("missing stdin"))?;
        let stdout = BufReader::new(
            child
                .stdout
                .take()
                .ok_or_else(|| Error::other("missing stdout"))?,
        );
        let mut client = Self {
            child,
            stdin,
            stdout,
            next_id: 1,
        };
        let canon = repo_root
            .canonicalize()
            .unwrap_or_else(|_| repo_root.to_path_buf());
        let root_uri = format!("file://{}", canon.display());
        let init = client.request(
            "initialize",
            &json!({
                "capabilities": {},
                "workspaceFolders": [{ "uri": root_uri, "name": "repo" }]
            }),
        )?;
        if init.get("result").is_none() {
            return Err(Error::other(format!("init failed: {init}")));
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
        let mut content_len = 0usize;
        loop {
            let mut line = String::new();
            if self.stdout.read_line(&mut line)? == 0 {
                return Err(Error::new(ErrorKind::UnexpectedEof, "lsp eof"));
            }
            if line == "\r\n" || line == "\n" {
                break;
            }
            if let Some(rest) = line.strip_prefix("Content-Length:") {
                content_len = rest.trim().parse().unwrap_or(0);
            }
        }
        let mut buf = vec![0u8; content_len];
        self.stdout.read_exact(&mut buf)?;
        serde_json::from_slice(&buf).map_err(Error::other)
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

    fn shutdown(mut self) {
        let _ = self.request("shutdown", &Value::Null);
        let _ = self.notify("exit", &Value::Null);
        let _ = self.child.wait();
    }
}

#[test]
fn lsp_exposes_and_resolves_lazy_extract_to_file_code_action() {
    let suite = Suite::new("f2-lsp-action").expect("suite");
    let repo = suite.scenario("repo").expect("scenario");
    repo.file("kiban.luau", r#"repo { default_branch = "main" }"#)
        .expect("kiban.luau");
    let ts_src = indoc! {r#"
        import { Buffer } from "node:buffer";

        export function parseHeader(raw: string): string {
          return Buffer.from(raw).toString("hex");
        }

        export function keepMe(): number {
          return 7;
        }
    "#};
    repo.file("src/http.ts", ts_src).expect("http.ts");

    let mut lsp = ExtractLspClient::spawn(repo.path()).expect("spawn lsp");
    let canon = repo
        .path()
        .join("src/http.ts")
        .canonicalize()
        .expect("canon");
    let uri = format!("file://{}", canon.display());
    lsp.notify(
        "textDocument/didOpen",
        &json!({
            "textDocument": {
                "uri": uri,
                "languageId": "typescript",
                "version": 1,
                "text": ts_src
            }
        }),
    )
    .expect("didOpen");

    // Request code actions on `parseHeader` (lines 2..4).
    let action_resp = lsp
        .request(
            "textDocument/codeAction",
            &json!({
                "textDocument": { "uri": uri },
                "range": {
                    "start": { "line": 2, "character": 0 },
                    "end": { "line": 4, "character": 1 }
                },
                "context": { "diagnostics": [] }
            }),
        )
        .expect("codeAction");
    let actions = action_resp["result"].as_array().expect("actions array");
    let stub = actions
        .iter()
        .find(|act| act["kind"].as_str() == Some("refactor.extract"))
        .expect("expected lazy refactor.extract code action")
        .clone();
    assert!(
        stub["edit"].is_null(),
        "lazy extract code action must defer WorkspaceEdit to codeAction/resolve: {stub}"
    );
    assert!(
        stub["data"].is_object(),
        "lazy extract code action must attach resolve token: {stub}"
    );

    // Resolve the lazy action and inspect the multi-file edit.
    let resolved_resp = lsp
        .request("codeAction/resolve", &stub)
        .expect("codeAction/resolve");
    let edit = &resolved_resp["result"]["edit"];
    assert!(
        edit["changes"].is_null(),
        "new-file WorkspaceEdit must emit documentChanges without duplicate changes map: {edit}"
    );
    let doc_changes = edit["documentChanges"]
        .as_array()
        .expect("documentChanges array for new-file creation");
    assert!(
        doc_changes
            .iter()
            .any(|op| op["kind"].as_str() == Some("create")),
        "documentChanges must include CreateFile op for target file: {edit}"
    );
    let text_doc_edits = doc_changes
        .iter()
        .filter(|op| op.get("textDocument").is_some())
        .count();
    assert_eq!(
        text_doc_edits, 2,
        "resolved extract action must edit source and new target file: {edit}"
    );

    lsp.shutdown();
}
