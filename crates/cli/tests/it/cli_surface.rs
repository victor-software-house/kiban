#[cfg(unix)]
use std::fs::Permissions;
#[cfg(unix)]
use std::os::unix::fs::{PermissionsExt as _, symlink};
#[cfg(unix)]
use std::path::Path;
use std::{fs, process::ExitCode, sync::Arc, thread};

use indoc::indoc;
use kiban::{
    cli::{build_app, execute},
    core::{cache::EvalCache, trust::TrustStore},
};
use rstest::rstest;
use serde_json::{Value, json};

use crate::common::{Suite, fixture_dir, run_kiban_bin, run_kiban_bin_in};

#[rstest]
#[case::root_help(&["--help"], "Usage: kiban")]
#[case::version(&["--version"], "kiban ")]
#[case::check_help(&["check", "--help"], "Usage: kiban check")]
#[case::fix_help(&["fix", "--help"], "Usage: kiban fix")]
#[case::plan_help(&["plan", "--help"], "Usage: kiban plan")]
#[case::hook_help(&["hook", "--help"], "Usage: kiban hook")]
#[case::ide_help(&["ide", "--help"], "Usage: kiban ide")]
#[case::trust_help(&["trust", "--help"], "Usage: kiban trust")]
#[case::lsp_help(&["lsp", "--help"], "Usage: kiban lsp")]
#[case::mcp_help(&["mcp", "--help"], "Usage: kiban mcp")]
#[case::completion_help(&["completion", "--help"], "Usage: kiban completion")]
#[case::arch_help(&["arch", "--help"], "Usage: kiban arch")]
#[case::arch_dsm_help(&["arch", "dsm", "--help"], "Usage: kiban arch dsm")]
#[case::refactor_help(&["refactor", "--help"], "Usage: kiban refactor")]
#[case::refactor_extract_file_help(&["refactor", "extract-file", "--help"], "Usage: kiban refactor extract-file")]
#[case::ast_help(&["ast", "--help"], "Usage: kiban ast")]
#[case::test_rule_help(&["test-rule", "--help"], "Usage: kiban test-rule")]
#[case::luau_api_help(&["luau-api", "--help"], "Usage: kiban luau-api")]
fn cli_help_and_version_commands_succeed(#[case] args: &[&str], #[case] expected: &str) {
    let (code, stdout, stderr) = run_kiban_bin(args);
    assert_eq!(code, ExitCode::SUCCESS, "stderr={stderr}");
    assert!(
        stdout.contains(expected),
        "expected stdout containing {expected:?}, got: {stdout:?}"
    );
}

#[rstest]
#[case::unknown_subcommand(&["nope"])]
#[case::check_unknown_flag(&["check", "--bogus"])]
#[case::check_bad_format(&["check", "--format", "xml"])]
#[case::plan_unknown_flag(&["plan", "--bogus"])]
#[case::fix_unknown_flag(&["fix", "--bogus"])]
#[case::trust_unknown_flag(&["trust", "--bogus"])]
fn cli_rejects_invalid_arguments_with_usage_exit_code(#[case] args: &[&str]) {
    let (code, _stdout, stderr) = run_kiban_bin(args);
    assert_eq!(code, ExitCode::from(2), "expected exit 2, stderr={stderr}");
    assert!(!stderr.trim().is_empty(), "usage error must explain itself");
}

#[rstest]
#[case::terminal("terminal")]
#[case::markdown("markdown")]
#[case::github("github")]
#[case::ai("ai")]
#[case::sarif("sarif")]
#[case::json("json")]
fn cli_check_renders_all_output_formats(#[case] format: &str) {
    let dir = fixture_dir("rules/rust/core");
    let dir_str = dir.display().to_string();
    let (code, stdout, stderr) =
        run_kiban_bin(&["check", "--dir", &dir_str, "--format", format, "--no-cache"]);
    assert_eq!(
        code,
        ExitCode::FAILURE,
        "violations must fail; stderr={stderr}"
    );
    match format {
        "json" => {
            let parsed: Value = serde_json::from_str(&stdout).expect("valid JSON output");
            assert!(
                parsed["diagnostics"]
                    .as_array()
                    .is_some_and(|arr| !arr.is_empty()),
                "json output must carry diagnostics"
            );
        }
        "sarif" => {
            let parsed: Value = serde_json::from_str(&stdout).expect("valid SARIF JSON output");
            assert_eq!(parsed["version"].as_str(), Some("2.1.0"), "SARIF 2.1.0");
            assert!(
                parsed["runs"][0]["results"]
                    .as_array()
                    .is_some_and(|arr| !arr.is_empty()),
                "SARIF output must carry results"
            );
        }
        "markdown" => {
            assert!(
                !stdout.contains('\x1b')
                    && stdout
                        .lines()
                        .any(|line| line.starts_with("- **error** [`rust/")
                            || line.starts_with("- **warning** [`rust/")),
                "expected GFM Markdown diagnostic bullet without ANSI, got: {stdout}"
            );
        }
        "github" => assert!(
            stdout
                .lines()
                .any(|line| line.starts_with("::error ") || line.starts_with("::warning ")),
            "expected GitHub annotation line, got: {stdout}"
        ),
        "ai" => assert!(
            stdout.starts_with("findings: total=") && stdout.contains("rust/"),
            "expected concise AI summary, got: {stdout}"
        ),
        _ => assert!(
            stdout.lines().any(|line| line.contains("rust/")),
            "expected terminal diagnostic with rule id, got: {stdout}"
        ),
    }
}

#[test]
fn cli_plan_json_and_clean_check_succeed() {
    let suite = Suite::new("cli-surface").expect("suite");
    let repo = suite.scenario("clean").expect("scenario");
    repo.file(
        "kiban.luau",
        indoc! {r#"
            use { "@std/rust" }
            repo { default_branch = "main" }
        "#},
    )
    .expect("kiban.luau");
    repo.file("src/lib.rs", "pub fn ok() -> u32 { 7 }\n")
        .expect("src/lib.rs");

    let dir_str = repo.path().display().to_string();
    let (plan_code, plan_out, plan_err) = run_kiban_bin(&["plan", "--dir", &dir_str, "--json"]);
    assert_eq!(plan_code, ExitCode::SUCCESS, "stderr={plan_err}");
    let plan: Value = serde_json::from_str(&plan_out).expect("plan json");
    assert_eq!(plan["repo"]["default_branch"].as_str(), Some("main"));

    let (check_code, check_out, check_err) =
        run_kiban_bin(&["check", "--dir", &dir_str, "--json", "--no-cache"]);
    assert_eq!(check_code, ExitCode::SUCCESS, "stderr={check_err}");
    let report: Value = serde_json::from_str(&check_out).expect("check json");
    assert_eq!(
        report["diagnostics"].as_array().map(Vec::len),
        Some(0),
        "clean repo must emit zero diagnostics"
    );
}

#[test]
fn cli_describe_skill_and_completions_work() {
    let (desc_code, desc_out, desc_err) = run_kiban_bin(&["describe", "--json"]);
    assert_eq!(desc_code, ExitCode::SUCCESS, "describe stderr={desc_err}");
    let catalog: Value = serde_json::from_str(&desc_out).expect("describe --json must be JSON");
    assert_eq!(catalog["name"].as_str(), Some("kiban"));

    let (sub_code, sub_out, sub_err) = run_kiban_bin(&["describe", "check", "--json"]);
    assert_eq!(
        sub_code,
        ExitCode::SUCCESS,
        "describe check stderr={sub_err}"
    );
    let sub_json: Value = serde_json::from_str(&sub_out).expect("describe check --json");
    assert_eq!(
        sub_json["path"]
            .as_array()
            .and_then(|arr| arr.first())
            .and_then(Value::as_str),
        Some("check"),
        "describe check must report check command metadata"
    );

    let (skill_code, skill_out, skill_err) = run_kiban_bin(&["skill"]);
    assert_eq!(skill_code, ExitCode::SUCCESS, "skill stderr={skill_err}");
    assert!(
        skill_out.lines().next() == Some("# kiban"),
        "skill output must begin with `# kiban`"
    );

    let (topic_code, topic_out, topic_err) = run_kiban_bin(&["skill", "packs"]);
    assert_eq!(topic_code, ExitCode::SUCCESS, "topic stderr={topic_err}");
    assert!(topic_out.lines().any(|line| line == "# kiban skill: packs"));
}

#[rstest]
#[case::bash("bash")]
#[case::zsh("zsh")]
#[case::fish("fish")]
#[case::pwsh("pwsh")]
#[case::elvish("elvish")]
fn cli_completion_prints_script_for_each_shell(#[case] shell: &str) {
    let (comp_code, comp_out, comp_err) = run_kiban_bin(&["completion", shell]);
    assert_eq!(
        comp_code,
        ExitCode::SUCCESS,
        "completion {shell} stderr={comp_err}"
    );
    assert!(
        !comp_out.trim().is_empty(),
        "completion {shell} must print a script"
    );
}

#[rstest]
#[case::commit_msg(&["commit-msg"])]
#[case::hook_head(&["hook", "head"])]
#[case::hook_pushed(&["hook", "pushed"])]
#[case::hook_lockfile(&["hook", "lockfile"])]
#[case::lsp(&["lsp"])]
#[case::mcp(&["mcp"])]
#[case::trust(&["trust"])]
fn hidden_commands_stay_hidden_from_mcp(#[case] hidden: &[&str]) {
    let app = build_app();
    let catalog = app.catalog();
    assert!(
        !catalog
            .command(hidden)
            .expect("command in catalog")
            .expose
            .mcp,
        "{hidden:?} must stay hidden from MCP"
    );
}

#[test]
fn mcp_server_exposes_catalog_tools_and_resources() {
    let app = build_app();
    let catalog = app.catalog();
    assert!(
        !catalog
            .command(&["check"])
            .expect("check in catalog")
            .hints
            .read_only,
        "check supports --fix and writes the cache so it must not be marked read_only"
    );

    let server = app.mcp_server(execute);

    let init = server
        .handle_message(&json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": "2025-06-18",
                "capabilities": {},
                "clientInfo": { "name": "test", "version": "0.1.0" }
            }
        }))
        .response
        .expect("initialize response");
    assert!(init["error"].is_null(), "initialize error: {init}");

    let tools_resp = server
        .handle_message(&json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/list",
            "params": {}
        }))
        .response
        .expect("tools/list response");
    let tools = tools_resp["result"]["tools"]
        .as_array()
        .expect("tools array");
    let mut tool_names: Vec<&str> = tools
        .iter()
        .filter_map(|tool| tool["name"].as_str())
        .collect();
    tool_names.sort_unstable();
    assert_eq!(
        tool_names,
        vec![
            "arch_dsm",
            "check",
            "fix",
            "ide_setup",
            "map",
            "plan",
            "preflight",
            "refactor_extract-file",
            "rewrite",
            "search",
        ],
        "MCP tools must exclude stdio, hook, trust, and completion commands"
    );
    let check_tool = tools
        .iter()
        .find(|tool| tool["name"].as_str() == Some("check"))
        .expect("check tool present");
    assert_eq!(
        check_tool["annotations"]["readOnlyHint"].as_bool(),
        Some(false),
        "check accepts fix=true and writes cache so it must not declare readOnlyHint"
    );

    let resources_resp = server
        .handle_message(&json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "resources/list",
            "params": {}
        }))
        .response
        .expect("resources/list response");
    let mut uris: Vec<&str> = resources_resp["result"]["resources"]
        .as_array()
        .expect("resources array")
        .iter()
        .filter_map(|res| res["uri"].as_str())
        .collect();
    uris.sort_unstable();
    assert_eq!(
        uris,
        vec![
            "ctl://kiban/catalog",
            "ctl://kiban/plan",
            "ctl://kiban/skill",
            "ctl://kiban/skill/artifacts",
            "ctl://kiban/skill/grammars",
            "ctl://kiban/skill/ide",
            "ctl://kiban/skill/ignore",
            "ctl://kiban/skill/packs",
            "ctl://kiban/skill/task-queue",
        ],
        "MCP resources must expose catalog, plan, skill, and skill topics"
    );
}

#[test]
fn mcp_server_executes_plan_tool_in_process() {
    let suite = Suite::new("mcp-server").expect("suite");
    let repo = suite.scenario("repo").expect("scenario");
    repo.file(
        "kiban.luau",
        indoc! {r#"
            use { "@std/rust" }
            repo { default_branch = "main" }
        "#},
    )
    .expect("kiban.luau");

    let server = build_app().mcp_server(execute);
    let call_resp = server
        .handle_message(&json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": {
                "name": "plan",
                "arguments": {
                    "dir": repo.path().display().to_string()
                }
            }
        }))
        .response
        .expect("tools/call response");
    assert!(
        call_resp["error"].is_null(),
        "tools/call error: {call_resp}"
    );
    assert_eq!(
        call_resp["result"]["structuredContent"]["repo"]["default_branch"].as_str(),
        Some("main"),
        "MCP plan tool must return structured Plan JSON: {call_resp}"
    );
}

#[cfg(unix)]
#[test]
fn private_persistence_enforces_modes_refuses_symlinks_and_serializes_writers() {
    let suite = Suite::new("private-io").expect("suite");
    let root = suite.scenario("state").expect("scenario");
    let state_dir = root
        .dir("private-state")
        .expect("create pre-existing state dir");
    fs::set_permissions(&state_dir, Permissions::from_mode(0o755))
        .expect("simulate pre-upgrade 0755 state dir");
    let trust_file = state_dir.join("trust.json");
    let cache_file = state_dir.join("eval.json");

    let mut store = TrustStore::new();
    store.trust(root.path());
    store.save(&trust_file).expect("save trust store");

    let dir_mode = fs::symlink_metadata(&state_dir)
        .expect("state dir meta")
        .permissions()
        .mode()
        & 0o777;
    let file_mode = fs::symlink_metadata(&trust_file)
        .expect("trust file meta")
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(dir_mode, 0o700, "private state dir must be 0700");
    assert_eq!(file_mode, 0o600, "private state file must be 0600");

    let loaded = TrustStore::load(&trust_file);
    assert!(loaded.is_trusted(root.path()), "saved trust must reload");

    let victim = root.file("victim.txt", "keep").expect("write victim");
    let link_target = state_dir.join("symlink.json");
    symlink(&victim, &link_target).expect("create symlink");
    assert!(
        store.save(&link_target).is_err(),
        "save must refuse to overwrite a symlink"
    );
    assert_eq!(
        root.read("victim.txt").expect("read victim"),
        "keep",
        "symlink target must stay untouched"
    );
    assert!(
        TrustStore::load(&link_target).roots().is_empty(),
        "load must ignore symlinked state files"
    );

    let shared_path = Arc::new(cache_file);
    let handles: Vec<_> = (0..8)
        .map(|idx| {
            let target = Arc::clone(&shared_path);
            thread::spawn(move || {
                let mut cache = EvalCache::new("digest-1");
                cache.record(
                    format!("src/file_{idx}.rs"),
                    format!("hash-{idx}"),
                    Vec::new(),
                );
                cache.save(&target).expect("concurrent EvalCache::save");
            })
        })
        .collect();
    for handle in handles {
        handle.join().expect("writer thread joined");
    }

    let final_cache = EvalCache::load(&shared_path, "digest-1");
    assert!(
        !final_cache.is_empty(),
        "concurrent locked saves must leave a valid cache"
    );
    let leftovers: Vec<String> = fs::read_dir(&state_dir)
        .expect("list state dir")
        .filter_map(Result::ok)
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|name| {
            name.contains(".tmp.")
                || Path::new(name)
                    .extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("lock"))
        })
        .collect();
    assert!(
        leftovers.is_empty(),
        "locked atomic saves must leave no .tmp or .lock files, found: {leftovers:?}"
    );
}

#[cfg(unix)]
#[test]
fn cli_check_explicit_cache_file_preserves_existing_parent_dir_mode() {
    let suite = Suite::new("cache-file-parent-mode").expect("suite");
    let repo = suite.scenario("repo").expect("scenario");
    repo.file(
        "kiban.luau",
        indoc! {r#"
            use { "@std/rust" }
            repo { default_branch = "main" }
        "#},
    )
    .expect("kiban.luau");
    repo.file("src/lib.rs", "pub fn ok() -> u32 { 7 }\n")
        .expect("src/lib.rs");

    fs::set_permissions(repo.path(), Permissions::from_mode(0o755))
        .expect("set repo dir mode 0755");
    let cache_file = repo.path().join("eval-cache.json");
    let dir_str = repo.path().display().to_string();
    let cache_str = cache_file.display().to_string();
    let (code, _stdout, stderr) = run_kiban_bin(&[
        "check",
        "--dir",
        &dir_str,
        "--cache-file",
        &cache_str,
        "--json",
    ]);
    assert_eq!(code, ExitCode::SUCCESS, "stderr={stderr}");

    let repo_mode = fs::symlink_metadata(repo.path())
        .expect("repo dir meta")
        .permissions()
        .mode()
        & 0o777;
    let file_mode = fs::symlink_metadata(&cache_file)
        .expect("cache file meta")
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(
        repo_mode, 0o755,
        "explicit --cache-file must not tighten permissions on an existing user directory"
    );
    assert_eq!(
        file_mode, 0o600,
        "explicit --cache-file must still write the cache file as 0600"
    );
}

#[test]
fn cli_plan_discovers_ancestor_root_and_stops_at_git_boundary() {
    let suite = Suite::new("upward-root").expect("suite");
    let repo = suite.scenario("repo").expect("scenario");
    repo.file(
        ".config/kiban.luau",
        indoc! {r#"
            use { "@std/rust" }
            repo { default_branch = "trunk" }
        "#},
    )
    .expect("config");
    let nested = repo.dir("crates/sub").expect("nested dir");
    let (code, stdout, stderr) = run_kiban_bin_in(&nested, &["plan", "--json"]);
    assert_eq!(code, ExitCode::SUCCESS, "stderr={stderr}");
    let plan: Value = serde_json::from_str(&stdout).expect("plan json");
    assert_eq!(plan["repo"]["default_branch"].as_str(), Some("trunk"));

    let child_git = repo.dir("child/.git").expect("child git dir");
    assert!(child_git.is_dir());
    let child_dir = repo.path().join("child");
    let (blocked_code, _stdout, _stderr) = run_kiban_bin_in(&child_dir, &["plan", "--json"]);
    assert_eq!(
        blocked_code,
        ExitCode::FAILURE,
        "child git repo must not inherit parent config"
    );
}
