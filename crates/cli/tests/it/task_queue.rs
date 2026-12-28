use std::{
    io::{self, Error, Write as _},
    path::Path,
    process::{Command, ExitCode, Stdio},
};

use indoc::indoc;
use insta::assert_snapshot;
use rstest::rstest;
use serde_json::{Value, json};

use crate::common::{
    Suite,
    lsp::{LspTestClient, file_uri},
    repo_filtered_settings, run_kiban_bin, run_kiban_bin_with_env,
};

fn run_mcp_kiban_check(repo_root: &Path, xdg_state: &Path) -> io::Result<Vec<Value>> {
    let dir_str = repo_root.display().to_string();
    let state_str = xdg_state.display().to_string();
    let mut child = Command::new(env!("CARGO_BIN_EXE_kiban"))
        .args(["mcp", "--dir", &dir_str, "--tools", "*"])
        .env("XDG_STATE_HOME", &state_str)
        .env_remove("GITHUB_ACTIONS")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    {
        let mut stdin = child
            .stdin
            .take()
            .ok_or_else(|| Error::other("missing mcp stdin"))?;
        let call = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": { "name": "kiban_check", "arguments": {} }
        });
        writeln!(stdin, "{call}")?;
    }
    let output = child.wait_with_output()?;
    if !output.status.success() {
        return Err(Error::other(format!(
            "kiban mcp failed: {}",
            String::from_utf8_lossy(&output.stderr)
        )));
    }
    let stdout = String::from_utf8(output.stdout).map_err(Error::other)?;
    let line = stdout
        .lines()
        .next()
        .ok_or_else(|| Error::other("missing mcp response line"))?;
    let resp: Value = serde_json::from_str(line).map_err(Error::other)?;
    resp["result"]["structuredContent"]["diagnostics"]
        .as_array()
        .cloned()
        .ok_or_else(|| Error::other(format!("missing diagnostics array in {resp}")))
}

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
#[case::luau_default(None, None, ExitCode::SUCCESS)]
#[case::env_overrides_luau(Some("alt.json"), None, ExitCode::FAILURE)]
#[case::cli_flag_beats_env(Some("alt.json"), Some("queue.json"), ExitCode::SUCCESS)]
fn task_queue_custom_json_schema_and_cli_env_override_order(
    #[case] env_source: Option<&str>,
    #[case] cli_source: Option<&str>,
    #[case] expected_code: ExitCode,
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
    let mut args = vec!["check", "--dir", &dir_str, "--no-cache", "--format", "json"];
    if let Some(flag_val) = cli_source {
        args.extend(["--task-source", flag_val]);
    }
    let envs: Vec<(&str, &str)> = env_source
        .map(|val| ("KIBAN_TASK_SOURCE", val))
        .into_iter()
        .collect();
    let (code, stdout, _stderr) = run_kiban_bin_with_env(&args, &envs);
    assert_eq!(
        code, expected_code,
        "precedence mismatch for env={env_source:?} cli={cli_source:?}: stdout={stdout}"
    );
}

#[test]
fn mcp_check_gates_untrusted_task_resolver_and_dynamic_grammars() {
    let suite = Suite::new("f6-f5-mcp-trust").expect("suite");
    let repo = suite.scenario("repo").expect("scenario");

    repo.file(
        ".kiban/init.luau",
        indoc! {r#"
            configure "disable" {
                on_unused_disable = "ignore",
            }
            grammars {
                dynamic = {
                    sql = {
                        library = "does_not_exist.so",
                        extensions = { "sql" },
                    },
                },
                on_missing = "error",
            }
            task_queue {
                enabled = true,
                on_unknown_task = "error",
                resolve = function(ctx)
                    return { { id = "T-500", status = "open" } }
                end,
            }
        "#},
    )
    .expect("init.luau");
    repo.file(
        "src/lib.rs",
        indoc! {"
            // kiban-disable-next-line dup/exact -- task:T-999
            pub fn gated() {}
        "},
    )
    .expect("src/lib.rs");

    let xdg_state = repo.dir(".xdg-state").expect("xdg state dir");
    let untrusted_diags = run_mcp_kiban_check(repo.path(), &xdg_state).expect("untrusted mcp");
    assert!(
        !untrusted_diags
            .iter()
            .any(|d| d["rule_id"].as_str() == Some("kiban/unknown-task")),
        "untrusted MCP check must block Phase-2 resolver and suppress unknown-task: {untrusted_diags:?}"
    );
    assert!(
        !untrusted_diags
            .iter()
            .any(|d| d["rule_id"].as_str() == Some("kiban/dynamic-grammar-missing")),
        "untrusted MCP check must disable dynamic grammar loading before disk probing: {untrusted_diags:?}"
    );

    let dir_str = repo.path().display().to_string();
    let state_str = xdg_state.display().to_string();
    let (trust_code, _trust_out, trust_err) = run_kiban_bin_with_env(
        &["trust", "--dir", &dir_str],
        &[("XDG_STATE_HOME", &state_str)],
    );
    assert_eq!(
        trust_code,
        ExitCode::SUCCESS,
        "kiban trust failed: {trust_err}"
    );

    let trusted_diags = run_mcp_kiban_check(repo.path(), &xdg_state).expect("trusted mcp");
    assert!(
        trusted_diags
            .iter()
            .any(|d| d["rule_id"].as_str() == Some("kiban/unknown-task")),
        "trusted MCP check positive control must run Phase-2 resolver and emit unknown-task: {trusted_diags:?}"
    );
    assert!(
        trusted_diags
            .iter()
            .any(|d| d["rule_id"].as_str() == Some("kiban/dynamic-grammar-missing")),
        "trusted MCP check positive control must probe dynamic grammars and emit missing diag: {trusted_diags:?}"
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

    let mut lsp = LspTestClient::spawn_with_xdg(repo.path(), xdg.path()).expect("spawn kiban lsp");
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

    let mut untrusted_lsp =
        LspTestClient::spawn_with_xdg(repo.path(), xdg.path()).expect("spawn untrusted lsp");
    let untrusted_diags = untrusted_lsp
        .did_open(&app_uri, "rust", src_text)
        .expect("untrusted diagnostics");
    assert_eq!(
        untrusted_diags,
        Vec::<Value>::new(),
        "untrusted LSP session must skip Phase-2 task resolver: {untrusted_diags:?}"
    );
    untrusted_lsp.shutdown().expect("shutdown untrusted lsp");

    let repo_dir = repo.path().display().to_string();
    let xdg_cache = xdg.path().join("cache").display().to_string();
    let xdg_config = xdg.path().join("config").display().to_string();
    let xdg_data = xdg.path().join("data").display().to_string();
    let xdg_state = xdg.path().join("state").display().to_string();
    let (trust_code, _trust_out, trust_err) = run_kiban_bin_with_env(
        &["trust", "--dir", &repo_dir],
        &[
            ("XDG_CACHE_HOME", &xdg_cache),
            ("XDG_CONFIG_HOME", &xdg_config),
            ("XDG_DATA_HOME", &xdg_data),
            ("XDG_STATE_HOME", &xdg_state),
        ],
    );
    assert_eq!(
        trust_code,
        ExitCode::SUCCESS,
        "kiban trust failed: {trust_err}"
    );

    let mut trusted_lsp =
        LspTestClient::spawn_with_xdg(repo.path(), xdg.path()).expect("spawn trusted lsp");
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
