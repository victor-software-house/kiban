use std::{io, process::ExitCode};

use indoc::indoc;
use insta::assert_snapshot;
use rstest::rstest;
use serde_json::{Value, json};

use crate::common::{
    Suite,
    lsp::{LspTestClient, file_uri},
    repo_filtered_settings, run_kiban_bin, run_kiban_bin_with_env,
};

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
    let mut args = vec![
        "check",
        "--dir",
        &custom_dir,
        "--no-cache",
        "--format",
        "json",
    ];
    if let Some(flag_val) = cli_file {
        args.extend(["--nested-ignore-file", flag_val]);
    }
    let envs: Vec<(&str, &str)> = env_file
        .map(|val| ("KIBAN_NESTED_IGNORE_FILE", val))
        .into_iter()
        .collect();
    let (_code, stdout, _stderr) = run_kiban_bin_with_env(&args, &envs);
    assert_eq!(
        diagnostic_paths(&stdout),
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

    let mut lsp = LspTestClient::spawn_with_xdg(sc.path(), xdg_root).expect("spawn lsp");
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

    let (saw_ignore_diag, saw_a_cleared) =
        wait_ignore_and_cleared(&mut lsp, &ignore_uri, &a_uri).expect("wait ignore refresh");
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

fn notify_watched_file(
    lsp: &mut LspTestClient,
    changed_uri: &str,
    change_type: u8,
    target_uri: &str,
) -> io::Result<Vec<Value>> {
    lsp.notify(
        "workspace/didChangeWatchedFiles",
        &json!({ "changes": [{ "uri": changed_uri, "type": change_type }] }),
    )?;
    lsp.wait_diagnostics(target_uri)
}

const WATCHED_INIT_LUAU: &str = indoc! {r#"
    rule "custom/no-todo" {
      lang = "rust",
      on = "line_comment",
      pattern = "TODO",
      message = "no TODO comments",
    }
    configure "disable" {
      on_unused_disable = "ignore",
    }
    ignore {
      on_missing_reason = "ignore",
      on_unused_ignore = "ignore",
    }
    task_queue {
      enabled = true,
      on_closed_task = "error",
    }
"#};

const WATCHED_UPDATED_LUAU: &str = indoc! {r#"
    configure "disable" {
      on_unused_disable = "ignore",
    }
    task_queue {
      enabled = true,
      on_closed_task = "error",
    }
"#};

#[test]
fn lsp_watched_files_notification_invalidates_ignore_task_and_config_caches() {
    let suite = Suite::new("f1-lsp-watched-files").expect("suite");
    let sc = suite.scenario("repo").expect("scenario");
    let xdg_sc = suite.scenario("xdg").expect("xdg scenario");
    for sub in ["cache/.keep", "config/.keep", "data/.keep", "state/.keep"] {
        xdg_sc.file(sub, "").expect("seed xdg dir");
    }

    sc.file(".kiban/init.luau", WATCHED_INIT_LUAU)
        .expect("init.luau");
    sc.file(
        "tasks.yaml",
        indoc! {"
            tasks:
              - id: T-104
                status: open
        "},
    )
    .expect("tasks.yaml");

    let a_src = indoc! {"
        // TODO in crate a
        // kiban-disable-next-line dup/exact -- task:T-104
        pub fn alpha() {}
    "};
    sc.file("crates/a/lib.rs", a_src).expect("crates/a/lib.rs");

    let a_uri = file_uri(&sc.path().join("crates/a/lib.rs"));
    let ignore_uri = file_uri(&sc.path().join("crates/a/.kibanignore"));
    let tasks_uri = file_uri(&sc.path().join("tasks.yaml"));
    let init_uri = file_uri(&sc.path().join(".kiban/init.luau"));

    let mut lsp = LspTestClient::spawn_with_xdg(sc.path(), xdg_sc.path()).expect("spawn lsp");
    let initial = lsp.did_open(&a_uri, "rust", a_src).expect("open a");
    assert_eq!(diag_codes(&initial), vec!["custom/no-todo"]);

    sc.file(
        "crates/a/.kibanignore",
        indoc! {"
            # reason: skip
            *.rs
        "},
    )
    .expect("write .kibanignore");
    let after_ignore = notify_watched_file(&mut lsp, &ignore_uri, 1, &a_uri).expect("ignore add");
    assert!(
        after_ignore.is_empty(),
        "watched .kibanignore must clear TODO: {after_ignore:?}"
    );

    sc.remove("crates/a/.kibanignore").expect("rm .kibanignore");
    let restored = notify_watched_file(&mut lsp, &ignore_uri, 3, &a_uri).expect("ignore remove");
    assert_eq!(diag_codes(&restored), vec!["custom/no-todo"]);

    sc.file(
        "tasks.yaml",
        indoc! {"
            tasks:
              - id: T-104
                status: done
        "},
    )
    .expect("close T-104");
    let after_tasks = notify_watched_file(&mut lsp, &tasks_uri, 2, &a_uri).expect("tasks update");
    assert_eq!(
        diag_codes(&after_tasks),
        vec!["custom/no-todo", "kiban/closed-task"],
        "watched tasks.yaml must flag closed task immediately"
    );

    sc.file(".kiban/init.luau", WATCHED_UPDATED_LUAU)
        .expect("update init.luau");
    let after_config = notify_watched_file(&mut lsp, &init_uri, 2, &a_uri).expect("config update");
    assert_eq!(
        diag_codes(&after_config),
        vec!["kiban/closed-task"],
        "watched init.luau must reload plan and clear removed rule"
    );

    lsp.shutdown().expect("shutdown lsp");
}

fn diag_codes(diags: &[Value]) -> Vec<&str> {
    let mut codes: Vec<&str> = diags.iter().filter_map(|d| d["code"].as_str()).collect();
    codes.sort_unstable();
    codes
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

fn wait_ignore_and_cleared(
    lsp: &mut LspTestClient,
    ignore_uri: &str,
    target_uri: &str,
) -> io::Result<(bool, bool)> {
    let mut saw_ignore_diag = false;
    let mut saw_cleared = false;
    while !(saw_ignore_diag && saw_cleared) {
        let msg = lsp.read_msg()?;
        if msg.get("method").and_then(Value::as_str) != Some("textDocument/publishDiagnostics") {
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
