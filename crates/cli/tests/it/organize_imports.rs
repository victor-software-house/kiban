//! End-to-end CLI, env precedence, and LSP `source.organizeImports` parity
//! tests for style-preserving import organization.

use std::{
    fs,
    io::{self, BufRead, BufReader, Error as IoError, ErrorKind, Read, Write},
    path::Path,
    process::{Child, ChildStdin, ChildStdout, Command, ExitCode, Stdio},
};

use indoc::indoc;
use insta::assert_snapshot;
use rstest::{Context, rstest};
use serde_json::{Value, json};

use crate::common::{Suite, case_settings, run_kiban_bin};

const KIBAN_BIN: &str = env!("CARGO_BIN_EXE_kiban");

struct OrganizeLspClient {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    next_id: i64,
}

impl OrganizeLspClient {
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
        let kinds = init["result"]["capabilities"]["codeActionProvider"]["codeActionKinds"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        if !kinds
            .iter()
            .any(|k| k.as_str() == Some("source.organizeImports"))
        {
            return Err(IoError::other(format!(
                "missing source.organizeImports capability in {init}"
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

fn apply_lsp_text_edits(source: &str, edits: &[Value]) -> io::Result<String> {
    let mut line_starts = vec![0usize];
    for (idx, byte) in source.bytes().enumerate() {
        if byte == b'\n' {
            line_starts.push(idx + 1);
        }
    }
    let pos_to_byte = |pos: &Value| -> usize {
        let line = usize::try_from(pos["line"].as_u64().unwrap_or(0)).unwrap_or(0);
        let col = usize::try_from(pos["character"].as_u64().unwrap_or(0)).unwrap_or(0);
        let base = line_starts.get(line).copied().unwrap_or(source.len());
        let mut utf16 = 0usize;
        let mut offset = base;
        for ch in source[base..].chars() {
            if utf16 >= col || ch == '\n' {
                break;
            }
            utf16 += ch.len_utf16();
            offset += ch.len_utf8();
        }
        offset
    };

    let mut spans: Vec<(usize, usize, &str)> = edits
        .iter()
        .map(|edit| {
            let start = pos_to_byte(&edit["range"]["start"]);
            let end = pos_to_byte(&edit["range"]["end"]);
            let new_text = edit["newText"].as_str().unwrap_or("");
            (start, end, new_text)
        })
        .collect();
    spans.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)));

    let mut bytes = source.as_bytes().to_vec();
    for (start, end, replacement) in spans {
        bytes.splice(start..end, replacement.as_bytes().iter().copied());
    }
    String::from_utf8(bytes).map_err(IoError::other)
}

#[rstest]
#[case::merge_duplicates(
    "src/merge.ts",
    indoc! {r#"
        import { b } from "./util";
        import { a } from "./util";

        export const value = [a, b];
    "#},
    indoc! {r#"
        import { a, b } from "./util";

        export const value = [a, b];
    "#}
)]
#[case::blank_lines_and_side_effect_fence(
    "src/fenced.ts",
    indoc! {r#"
        import z from "z-pkg";
        import a from "a-pkg";

        import { late } from "./late";
        import "./setup";
        import { early } from "./early";
        import { alpha } from "./alpha";

        export const out = [a, z, late, early, alpha];
    "#},
    indoc! {r#"
        import a from "a-pkg";
        import z from "z-pkg";

        import { late } from "./late";
        import "./setup";
        import { alpha } from "./alpha";
        import { early } from "./early";

        export const out = [a, z, late, early, alpha];
    "#}
)]
fn cli_check_fix_and_lsp_organize_imports_emit_byte_identical_edits(
    #[context] ctx: Context,
    #[case] rel_path: &str,
    #[case] original: &str,
    #[case] expected: &str,
) {
    let suite = Suite::new("organize-imports-parity").expect("suite");
    let repo = suite.scenario("repo").expect("scenario");
    repo.file(
        ".kiban/init.luau",
        indoc! {r#"
            configure "imports" {
              organize = {
                enabled = true,
                group_strategy = "preserve_blank_lines",
                sort_mode = "auto",
                default_sort_mode = "lex_insensitive",
                side_effect_boundary = true,
                merge_duplicates = true,
              },
            }
        "#},
    )
    .expect("init.luau");
    repo.file(rel_path, original).expect("source file");

    let root_str = repo.path().display().to_string();

    // 1. `kiban check --fix --dry-run --json`
    let (check_code, check_stdout, check_stderr) = run_kiban_bin(&[
        "check",
        "--dir",
        &root_str,
        "--fix",
        "--dry-run",
        "--json",
        "--no-cache",
    ]);
    assert_eq!(check_code, ExitCode::SUCCESS, "stderr={check_stderr}");
    let check_plan: Value = serde_json::from_str(&check_stdout).expect("check EditPlan json");

    // 2. `kiban fix --dry-run --json`
    let (fix_code, fix_stdout, fix_stderr) =
        run_kiban_bin(&["fix", "--dir", &root_str, "--dry-run", "--json"]);
    assert_eq!(fix_code, ExitCode::SUCCESS, "stderr={fix_stderr}");
    let fix_plan: Value = serde_json::from_str(&fix_stdout).expect("fix EditPlan json");

    assert_eq!(
        check_plan["files"][0]["edits"], fix_plan["files"][0]["edits"],
        "kiban check --fix --dry-run and kiban fix --dry-run must emit identical byte edits"
    );
    assert_eq!(
        check_plan["files"][0]["unified_diff"], fix_plan["files"][0]["unified_diff"],
        "unified diffs must match across check and fix"
    );
    let unified_diff = fix_plan["files"][0]["unified_diff"]
        .as_str()
        .expect("unified_diff string");
    case_settings(&ctx).bind(|| assert_snapshot!(unified_diff));

    // 3. `kiban lsp` `source.organizeImports`
    let canon_root = repo
        .path()
        .canonicalize()
        .unwrap_or_else(|_| repo.path().to_path_buf());
    let file_uri = format!("file://{}/{rel_path}", canon_root.display());
    let mut lsp = OrganizeLspClient::spawn(repo.path()).expect("spawn lsp");
    lsp.notify(
        "textDocument/didOpen",
        &json!({
            "textDocument": {
                "uri": file_uri,
                "languageId": "typescript",
                "version": 1,
                "text": original,
            }
        }),
    )
    .expect("didOpen");

    let ca_resp = lsp
        .request(
            "textDocument/codeAction",
            &json!({
                "textDocument": { "uri": file_uri },
                "range": { "start": { "line": 0, "character": 0 }, "end": { "line": 0, "character": 0 } },
                "context": {
                    "diagnostics": [],
                    "only": ["source.organizeImports"],
                }
            }),
        )
        .expect("codeAction source.organizeImports");
    let actions = ca_resp["result"].as_array().expect("code actions array");
    let organize = actions
        .iter()
        .find(|act| act["kind"].as_str() == Some("source.organizeImports"))
        .expect("source.organizeImports code action present");
    let lsp_edits = organize["edit"]["changes"][&file_uri]
        .as_array()
        .expect("WorkspaceEdit changes for open document");
    let lsp_applied =
        apply_lsp_text_edits(original, lsp_edits).expect("valid utf8 after LSP edits");
    lsp.shutdown();

    // 4. `kiban fix` writes the same bytes on disk.
    let (apply_code, _apply_out, apply_err) = run_kiban_bin(&["fix", "--dir", &root_str]);
    assert_eq!(apply_code, ExitCode::SUCCESS, "stderr={apply_err}");
    let disk_after_fix = fs::read_to_string(repo.path().join(rel_path)).expect("read fixed file");

    assert_eq!(lsp_applied, expected, "LSP output matches expected");
    assert_eq!(
        disk_after_fix, lsp_applied,
        "CLI kiban fix and LSP source.organizeImports must be byte-identical"
    );
}

#[test]
fn cli_flag_overrides_env_and_luau_import_sort_order() {
    let suite = Suite::new("organize-imports-precedence").expect("suite");
    let repo = suite.scenario("repo").expect("scenario");
    repo.file(
        ".kiban/init.luau",
        indoc! {r#"
            configure "imports" {
              organize = {
                enabled = true,
                sort_mode = "auto",
                default_sort_mode = "lex_insensitive",
              },
            }
        "#},
    )
    .expect("init.luau");
    let source = indoc! {r#"
        import m10 from "./mod10";
        import m2 from "./mod2";
        import m1 from "./mod1";

        export const items = [m1, m2, m10];
    "#};
    repo.file("src/natural.ts", source).expect("natural.ts");
    let root_str = repo.path().display().to_string();

    // Env overrides Luau (`KIBAN_IMPORT_SORT=lex_sensitive`), while explicit
    // CLI flag (`--import-sort natural`) wins over both env and Luau.
    let env_only = Command::new(KIBAN_BIN)
        .env("KIBAN_IMPORT_SORT", "lex_sensitive")
        .args(["fix", "--dir", &root_str, "--dry-run", "--json"])
        .output()
        .expect("run fix with env");
    assert!(env_only.status.success());
    let env_plan: Value = serde_json::from_slice(&env_only.stdout).expect("env plan json");
    let env_replacement = env_plan["files"][0]["edits"][0]["replacement"]
        .as_str()
        .expect("env replacement");
    assert_eq!(
        env_replacement,
        indoc! {r#"
            import m1 from "./mod1";
            import m10 from "./mod10";
            import m2 from "./mod2";"#},
        "lex_sensitive orders mod10 before mod2"
    );

    let flag_wins = Command::new(KIBAN_BIN)
        .env("KIBAN_IMPORT_SORT", "lex_sensitive")
        .args([
            "fix",
            "--dir",
            &root_str,
            "--import-sort",
            "natural",
            "--dry-run",
            "--json",
        ])
        .output()
        .expect("run fix with flag overriding env");
    assert!(flag_wins.status.success());
    let flag_plan: Value = serde_json::from_slice(&flag_wins.stdout).expect("flag plan json");
    let flag_replacement = flag_plan["files"][0]["edits"][0]["replacement"]
        .as_str()
        .expect("flag replacement");
    assert_eq!(
        flag_replacement,
        indoc! {r#"
            import m1 from "./mod1";
            import m2 from "./mod2";
            import m10 from "./mod10";"#},
        "natural order puts mod2 before mod10"
    );

    // Invalid flag values return exit code 2.
    let (bad_code, _out, bad_err) =
        run_kiban_bin(&["fix", "--dir", &root_str, "--import-sort", "bogus"]);
    assert_eq!(bad_code, ExitCode::from(2), "stderr={bad_err}");
    let (bad_group_code, _out, bad_group_err) =
        run_kiban_bin(&["check", "--dir", &root_str, "--import-groups", "bogus"]);
    assert_eq!(bad_group_code, ExitCode::from(2), "stderr={bad_group_err}");
}
