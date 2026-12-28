//! End-to-end integration tests for bounded git co-change checks,
//! unfinished-migration guards, shallow-history evidence reporting, and
//! CLI/env/config flag precedence.

use std::{
    fs,
    io::{self, Error as IoError},
    path::Path,
    process::{Command, ExitCode, Stdio},
};

use indoc::indoc;
use serde_json::Value;

use crate::common::{Scenario, Suite, run_kiban_bin};

fn run_git(repo: &Path, args: &[&str]) -> io::Result<()> {
    let out = Command::new("git")
        .current_dir(repo)
        .env("GIT_AUTHOR_NAME", "Test")
        .env("GIT_AUTHOR_EMAIL", "test@example.com")
        .env("GIT_COMMITTER_NAME", "Test")
        .env("GIT_COMMITTER_EMAIL", "test@example.com")
        .args(args)
        .output()?;
    if !out.status.success() {
        return Err(IoError::other(format!(
            "git {args:?} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        )));
    }
    Ok(())
}

#[expect(
    clippy::expect_used,
    reason = "integration test helper spawns kiban binary"
)]
fn run_kiban_with_env(args: &[&str], envs: &[(&str, &str)]) -> (ExitCode, String, String) {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_kiban"));
    cmd.args(args).stdin(Stdio::null());
    for &(key, val) in envs {
        cmd.env(key, val);
    }
    let output = cmd.output().expect("spawn kiban binary");
    let raw_code = output.status.code().unwrap_or(1);
    let code = ExitCode::from(u8::try_from(raw_code).unwrap_or(1));
    (
        code,
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}

fn seed_cochange_repo(repo: &Scenario, extra_config: &str) -> io::Result<()> {
    run_git(repo.path(), &["init", "-b", "main"])?;
    repo.file(
        ".kiban/init.luau",
        format!(
            indoc! {r#"
                repo {{ default_branch = "main" }}
                configure "history" {{
                  co_change = {{
                    enabled = true,
                    min_history_commits = 10,
                    min_co_change_count = 5,
                    min_confidence = 0.70,
                    max_files_per_commit = 30,
                    {extra}
                  }},
                }}
            "#},
            extra = extra_config
        ),
    )?;
    for idx in 0..8 {
        repo.file("src/schema.rs", format!("pub const V: u32 = {idx};\n"))?;
        repo.file("docs/schema.md", format!("# Schema v{idx}\n"))?;
        run_git(repo.path(), &["add", "."])?;
        run_git(repo.path(), &["commit", "-m", &format!("cochange {idx}")])?;
    }
    for idx in 8..10 {
        repo.file("src/schema.rs", format!("pub const V: u32 = {idx};\n"))?;
        run_git(repo.path(), &["add", "."])?;
        run_git(repo.path(), &["commit", "-m", &format!("solo {idx}")])?;
    }
    Ok(())
}

#[test]
fn cochange_flags_missing_partner_writes_cache_and_honors_allow_pairs() {
    let suite = Suite::new("f7-cochange").expect("suite");
    let repo = suite.scenario("partner").expect("scenario");
    seed_cochange_repo(&repo, "").expect("seed cochange repo");

    // Edit only src/schema.rs without updating docs/schema.md.
    repo.file("src/schema.rs", "pub const V: u32 = 99;\n")
        .expect("edit schema");
    let dir_str = repo.path().display().to_string();

    let (code, stdout, stderr) = run_kiban_bin(&[
        "check",
        "--dir",
        &dir_str,
        "--changed",
        "--json",
        "--no-cache",
    ]);
    assert_eq!(code, ExitCode::SUCCESS, "warn exits 0; stderr={stderr}");
    let parsed: Value = serde_json::from_str(&stdout).expect("check json");
    let hits: Vec<&Value> = parsed["diagnostics"]
        .as_array()
        .expect("diagnostics")
        .iter()
        .filter(|d| d["rule_id"].as_str() == Some("arch/history/co-change"))
        .collect();
    assert_eq!(hits.len(), 1, "expected 1 missing-partner hit: {parsed}");
    assert_eq!(
        hits[0]["message"].as_str(),
        Some(
            "edited `src/schema.rs` without co-change partner `docs/schema.md` (8/10 commits, 80%)"
        ),
        "expected docs/schema.md and 80% coupling ratio"
    );

    // Cache file must exist under .kiban/cache/cochange-*.bin.
    let cache_dir = repo.path().join(".kiban/cache");
    let cache_files: Vec<String> = fs::read_dir(&cache_dir)
        .expect("read .kiban/cache")
        .filter_map(Result::ok)
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|name| name.starts_with("cochange-"))
        .collect();
    assert_eq!(
        cache_files.len(),
        1,
        "expected one cochange cache file under .kiban/cache, got: {cache_files:?}"
    );

    // Second run at same HEAD reuses cache and produces identical diagnostics.
    let (code2, stdout2, stderr2) = run_kiban_bin(&[
        "check",
        "--dir",
        &dir_str,
        "--changed",
        "--json",
        "--no-cache",
    ]);
    assert_eq!(code2, ExitCode::SUCCESS, "stderr={stderr2}");
    let parsed2: Value = serde_json::from_str(&stdout2).expect("second check json");
    let hits2_count = parsed2["diagnostics"]
        .as_array()
        .expect("diagnostics")
        .iter()
        .filter(|d| d["rule_id"].as_str() == Some("arch/history/co-change"))
        .count();
    assert_eq!(hits2_count, 1, "cached run preserves missing-partner hit");

    // Exempting the pair via allow_pairs suppresses the report.
    repo.file(
        ".kiban/init.luau",
        indoc! {r#"
            repo { default_branch = "main" }
            configure "history" {
              co_change = {
                enabled = true,
                min_history_commits = 10,
                min_co_change_count = 5,
                min_confidence = 0.70,
                allow_pairs = {
                  { a = "src/schema.rs", b = "docs/schema.md", reason = "independent edits" },
                },
              },
            }
        "#},
    )
    .expect("update config with allow_pairs");
    let (code3, stdout3, stderr3) = run_kiban_bin(&[
        "check",
        "--dir",
        &dir_str,
        "--changed",
        "--json",
        "--no-cache",
    ]);
    assert_eq!(code3, ExitCode::SUCCESS, "stderr={stderr3}");
    let parsed3: Value = serde_json::from_str(&stdout3).expect("allow_pairs json");
    let hits3: Vec<&Value> = parsed3["diagnostics"]
        .as_array()
        .expect("diagnostics")
        .iter()
        .filter(|d| d["rule_id"].as_str() == Some("arch/history/co-change"))
        .collect();
    assert!(
        hits3.is_empty(),
        "allow_pairs must suppress co-change report: {hits3:?}"
    );
}

#[test]
fn cochange_skips_bulk_refactor_commits_over_max_files_per_commit() {
    let suite = Suite::new("f7-bulk").expect("suite");
    let repo = suite.scenario("bulk").expect("scenario");
    run_git(repo.path(), &["init", "-b", "main"]).expect("git init");
    repo.file(
        ".kiban/init.luau",
        indoc! {r#"
            repo { default_branch = "main" }
            configure "history" {
              co_change = {
                enabled = true,
                min_history_commits = 5,
                max_files_per_commit = 30,
                min_co_change_count = 5,
                min_confidence = 0.70,
              },
            }
        "#},
    )
    .expect("config");

    for commit_idx in 0..6 {
        for file_idx in 0..45 {
            repo.file(
                format!("src/f_{file_idx}.rs"),
                format!("pub const N: u32 = {commit_idx};\n"),
            )
            .expect("write bulk file");
        }
        run_git(repo.path(), &["add", "."]).expect("git add");
        run_git(
            repo.path(),
            &["commit", "-m", &format!("bulk {commit_idx}")],
        )
        .expect("git commit");
    }

    repo.file("src/f_0.rs", "pub const N: u32 = 999;\n")
        .expect("edit single file");
    let dir_str = repo.path().display().to_string();
    let (code, stdout, stderr) = run_kiban_bin(&[
        "check",
        "--dir",
        &dir_str,
        "--changed",
        "--json",
        "--no-cache",
    ]);
    assert_eq!(code, ExitCode::SUCCESS, "stderr={stderr}");
    let parsed: Value = serde_json::from_str(&stdout).expect("bulk json");
    let hits: Vec<&Value> = parsed["diagnostics"]
        .as_array()
        .expect("diagnostics")
        .iter()
        .filter(|d| d["rule_id"].as_str() == Some("arch/history/co-change"))
        .collect();
    assert!(
        hits.is_empty(),
        "45-file bulk commits must not pair unrelated files: {hits:?}"
    );
}

#[test]
fn declarative_and_heuristic_migration_guards_report_remaining_sites() {
    let suite = Suite::new("f7-migrations").expect("suite");
    let repo = suite.scenario("migrate").expect("scenario");
    run_git(repo.path(), &["init", "-b", "main"]).expect("git init");

    repo.file(
        ".kiban/init.luau",
        indoc! {r#"
            repo { default_branch = "main" }
            configure "history" {
              migrations = {
                enabled = true,
                severity = "warn",
                heuristic_enabled = true,
                min_migrated_sites = 3,
                rules = {
                  { from = "legacy_parse", to = "parse_v2", allow_remaining = 0, scope = "src/**/*.rs" },
                },
              },
            }
        "#},
    )
    .expect("config");

    repo.file(
        "src/lib.rs",
        indoc! {r#"
            pub fn legacy_parse(_s: &str) -> u32 { 0 }
            pub fn parse_v2(_s: &str) -> u32 { 1 }
            pub fn old_helper(_n: u32) {}
            pub fn new_helper(_n: u32) {}
            pub fn p1() -> u32 { legacy_parse("a") }
            pub fn p2() -> u32 { legacy_parse("b") }
            pub fn h1() { old_helper(1); }
            pub fn h2() { old_helper(2); }
            pub fn h3() { old_helper(3); }
            pub fn h4() { old_helper(4); }
        "#},
    )
    .expect("src/lib.rs");
    run_git(repo.path(), &["add", "."]).expect("git add");
    run_git(repo.path(), &["commit", "-m", "initial"]).expect("git commit");

    // Migrate 3 of 4 old_helper calls to new_helper in working tree.
    repo.file(
        "src/lib.rs",
        indoc! {r#"
            pub fn legacy_parse(_s: &str) -> u32 { 0 }
            pub fn parse_v2(_s: &str) -> u32 { 1 }
            pub fn old_helper(_n: u32) {}
            pub fn new_helper(_n: u32) {}
            pub fn p1() -> u32 { legacy_parse("a") }
            pub fn p2() -> u32 { legacy_parse("b") }
            pub fn h1() { new_helper(1); }
            pub fn h2() { new_helper(2); }
            pub fn h3() { new_helper(3); }
            pub fn h4() { old_helper(4); }
        "#},
    )
    .expect("migrate 3 calls");

    let dir_str = repo.path().display().to_string();
    let (code, stdout, stderr) = run_kiban_bin(&[
        "check",
        "--dir",
        &dir_str,
        "--changed",
        "--json",
        "--no-cache",
    ]);
    assert_eq!(code, ExitCode::SUCCESS, "warn exits 0; stderr={stderr}");
    let parsed: Value = serde_json::from_str(&stdout).expect("migration json");
    let diags = parsed["diagnostics"].as_array().expect("diagnostics");

    let decl_hits: Vec<&Value> = diags
        .iter()
        .filter(|d| d["rule_id"].as_str() == Some("arch/history/migration"))
        .collect();
    assert_eq!(
        decl_hits.len(),
        2,
        "expected both remaining legacy_parse call sites: {decl_hits:?}"
    );
    assert!(
        decl_hits.iter().all(|d| d["message"]
            .as_str()
            .is_some_and(|m| m.contains("parse_v2"))),
        "declarative hits must name parse_v2: {decl_hits:?}"
    );

    let heur_hits: Vec<&Value> = diags
        .iter()
        .filter(|d| d["rule_id"].as_str() == Some("arch/history/migration-heuristic"))
        .collect();
    assert_eq!(
        heur_hits.len(),
        1,
        "expected 1 remaining old_helper site: {heur_hits:?}"
    );
    assert_eq!(
        heur_hits[0]["span"]["line"].as_u64(),
        Some(10),
        "remaining old_helper site on line 10: {heur_hits:?}"
    );
}

#[test]
fn shallow_clone_warns_by_default_and_fails_under_require_evidence() {
    let suite = Suite::new("f7-shallow").expect("suite");
    let origin = suite.scenario("origin").expect("origin");
    run_git(origin.path(), &["init", "-b", "main"]).expect("git init");
    origin
        .file(".kiban/init.luau", r#"repo { default_branch = "main" }"#)
        .expect("config");
    for idx in 0..4 {
        origin
            .file("src/lib.rs", format!("pub const V: u32 = {idx};\n"))
            .expect("write file");
        run_git(origin.path(), &["add", "."]).expect("git add");
        run_git(origin.path(), &["commit", "-m", &format!("c{idx}")]).expect("git commit");
    }

    let shallow_root = suite.scenario("shallow-holder").expect("shallow holder");
    let clone_dir = shallow_root.path().join("clone");
    let origin_url = format!("file://{}", origin.path().display());
    let clone_out = Command::new("git")
        .args(["clone", "--depth", "1", &origin_url])
        .arg(&clone_dir)
        .output()
        .expect("git clone --depth 1");
    assert!(
        clone_out.status.success(),
        "shallow clone failed: {}",
        String::from_utf8_lossy(&clone_out.stderr)
    );

    let clone_str = clone_dir.display().to_string();
    let (warn_code, warn_out, warn_err) = run_kiban_bin(&[
        "check",
        "--dir",
        &clone_str,
        "--changed",
        "--co-change",
        "--json",
        "--no-cache",
    ]);
    assert_eq!(
        warn_code,
        ExitCode::SUCCESS,
        "shallow warning exits 0 without --require-evidence; stderr={warn_err}"
    );
    let warn_json: Value = serde_json::from_str(&warn_out).expect("warn json");
    let shallow_hits = warn_json["diagnostics"]
        .as_array()
        .expect("diagnostics")
        .iter()
        .filter(|d| d["rule_id"].as_str() == Some("arch/history/shallow"))
        .count();
    assert_eq!(
        shallow_hits, 1,
        "expected degraded-history warning on shallow clone: {warn_json}"
    );

    let (strict_code, strict_out, strict_err) = run_kiban_bin(&[
        "check",
        "--dir",
        &clone_str,
        "--changed",
        "--co-change",
        "--require-evidence",
        "--json",
        "--no-cache",
    ]);
    assert_eq!(
        strict_code,
        ExitCode::FAILURE,
        "--require-evidence must fail non-zero on shallow clone; stderr={strict_err}"
    );
    let strict_json: Value = serde_json::from_str(&strict_out).expect("strict json");
    assert!(
        strict_json["diagnostics"]
            .as_array()
            .expect("diagnostics")
            .iter()
            .any(|d| d["rule_id"].as_str() == Some("arch/evidence")
                && d["severity"].as_str() == Some("error")),
        "strict shallow check must emit coverage-gap error: {strict_json}"
    );
}

#[test]
fn cli_flag_env_and_config_precedence_order_is_honored() {
    let suite = Suite::new("f7-precedence").expect("suite");
    let repo = suite.scenario("repo").expect("scenario");
    seed_cochange_repo(&repo, "enabled = false,").expect("seed disabled cochange");
    repo.file("src/schema.rs", "pub const V: u32 = 42;\n")
        .expect("edit schema");
    let dir_str = repo.path().display().to_string();

    // 1. Config sets enabled = false -> zero co-change hits.
    let (code_off, out_off, err_off) = run_kiban_bin(&[
        "check",
        "--dir",
        &dir_str,
        "--changed",
        "--json",
        "--no-cache",
    ]);
    assert_eq!(code_off, ExitCode::SUCCESS, "stderr={err_off}");
    let json_off: Value = serde_json::from_str(&out_off).expect("off json");
    assert!(
        json_off["diagnostics"]
            .as_array()
            .expect("diags")
            .iter()
            .all(|d| d["rule_id"].as_str() != Some("arch/history/co-change")),
        "config disabled must emit no co-change hit"
    );

    // 2. Env KIBAN_CO_CHANGE=true overrides config enabled = false.
    let (code_env, out_env, err_env) = run_kiban_with_env(
        &[
            "check",
            "--dir",
            &dir_str,
            "--changed",
            "--json",
            "--no-cache",
        ],
        &[("KIBAN_CO_CHANGE", "true")],
    );
    assert_eq!(code_env, ExitCode::SUCCESS, "stderr={err_env}");
    let json_env: Value = serde_json::from_str(&out_env).expect("env json");
    assert!(
        json_env["diagnostics"]
            .as_array()
            .expect("diags")
            .iter()
            .any(|d| d["rule_id"].as_str() == Some("arch/history/co-change")),
        "KIBAN_CO_CHANGE=true must enable co-change over config"
    );

    // 3. CLI --no-co-change overrides KIBAN_CO_CHANGE=true.
    let (code_cli, out_cli, err_cli) = run_kiban_with_env(
        &[
            "check",
            "--dir",
            &dir_str,
            "--changed",
            "--no-co-change",
            "--json",
            "--no-cache",
        ],
        &[("KIBAN_CO_CHANGE", "true")],
    );
    assert_eq!(code_cli, ExitCode::SUCCESS, "stderr={err_cli}");
    let json_cli: Value = serde_json::from_str(&out_cli).expect("cli override json");
    assert!(
        json_cli["diagnostics"]
            .as_array()
            .expect("diags")
            .iter()
            .all(|d| d["rule_id"].as_str() != Some("arch/history/co-change")),
        "--no-co-change must win over KIBAN_CO_CHANGE=true"
    );

    // 4. Invalid --co-change-window 0 exits with usage code 2.
    let (bad_code, _stdout, bad_err) = run_kiban_bin(&[
        "check",
        "--dir",
        &dir_str,
        "--co-change",
        "--co-change-window",
        "0",
    ]);
    assert_eq!(
        bad_code,
        ExitCode::from(2),
        "window=0 must exit 2; stderr={bad_err}"
    );
}
