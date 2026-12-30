use std::process::ExitCode;

use indoc::indoc;
use insta::assert_snapshot;
use kiban::{
    core::{
        cache::{CacheMode, CacheSource, RemoteCacheConfig, RemoteCacheWrite},
        pack::BuiltinPackSource,
    },
    engine::{
        engine::{CheckOptions, run_check},
        files::FileScope,
    },
    luau::sandbox::evaluate_plan,
    syntax::{Parser, lang::Language},
};
use rstest::rstest;

use crate::common::{Suite, check_dir, fixture_dir, render_diagnostics, run_kiban_bin};

#[rstest]
#[case::rust(Language::Rust, "pub fn answer() -> usize { 42 }")]
#[case::bash(Language::Bash, "echo ok")]
#[case::nix(Language::Nix, "{ pkgs }: pkgs.hello")]
#[case::toml(Language::Toml, "name = 'kiban'")]
#[case::yaml(Language::Yaml, "name: CI")]
#[case::luau(Language::Luau, "local x: number = 1")]
#[case::swift(Language::Swift, "let value: Int = 1")]
#[case::go(Language::Go, "package main")]
#[case::python(Language::Python, indoc! {"
    def answer() -> int:
        return 42
"})]
#[case::typescript(Language::TypeScript, "export const x: number = 1;")]
#[case::tsx(Language::Tsx, "export const El = () => <div />;")]
fn all_static_grammars_parse_cleanly(#[case] lang: Language, #[case] src: &str) {
    let mut parser = Parser::new();
    parser
        .set_language(&lang.grammar())
        .expect("static grammar must load cleanly");
    let tree = parser
        .parse(src, None)
        .expect("static grammar must produce a tree");
    assert!(
        !tree.root_node().has_error(),
        "sample for {} must parse without syntax errors",
        lang.as_str()
    );
}

#[test]
fn evaluates_rust_rules_custom_rules_suppressions_and_generated_exclusions() {
    let report = check_dir(&fixture_dir("rules/rust/core")).expect("rules/rust/core must check");
    assert_snapshot!(
        "rust_core_diagnostics",
        render_diagnostics(&report.diagnostics)
    );
}

#[test]
fn incremental_blake3_cache_hits_and_invalidates_on_config_change() {
    let fixture = fixture_dir("rules/rust/core");
    let suite = Suite::new("cache").expect("must create temp suite");
    let scenario = suite.scenario("blake3").expect("must create temp scenario");
    let mut plan =
        evaluate_plan(&fixture, &BuiltinPackSource).expect("rules/rust/core plan must evaluate");

    let opts = CheckOptions {
        scope: FileScope::All,
        cache_mode: CacheMode::Enabled,
        cache_file: Some(scenario.cache_file()),
        remote_cache: None,
        selectors: Vec::new(),
        ..CheckOptions::default()
    };

    let first = run_check(&fixture, &plan, &opts).expect("first run must succeed");
    assert_eq!(first.cache_hits, 0, "cold run must have zero cache hits");
    assert_eq!(first.cache_source, CacheSource::Cold);

    let second = run_check(&fixture, &plan, &opts).expect("second run must succeed");
    assert_eq!(
        second.cache_hits, first.files_scanned,
        "warm run must serve every file from incremental BLAKE3 cache"
    );
    assert_eq!(second.cache_source, CacheSource::Local);
    assert_eq!(
        second.diagnostics, first.diagnostics,
        "cached diagnostics must match fresh run exactly"
    );

    plan.config_digest = "changed-config-digest".to_owned();
    let invalidated = run_check(&fixture, &plan, &opts).expect("invalidated run must succeed");
    assert_eq!(
        invalidated.cache_hits, 0,
        "changing config_digest must invalidate every cached entry"
    );
    assert_eq!(invalidated.cache_source, CacheSource::Cold);
}

#[test]
fn remote_blake3_cache_hydrates_cold_local_and_invalidates_on_config_change() {
    let fixture = fixture_dir("rules/rust/core");
    let suite = Suite::new("remote-cache").expect("create suite");
    let remote_dir = suite.scenario("remote").expect("remote dir");
    let writer = suite.scenario("writer").expect("writer dir");
    let reader = suite.scenario("reader").expect("reader dir");
    let mut plan = evaluate_plan(&fixture, &BuiltinPackSource).expect("plan");

    let endpoint = format!("file://{}", remote_dir.path().display());
    let writer_opts = CheckOptions {
        scope: FileScope::All,
        cache_mode: CacheMode::Enabled,
        cache_file: Some(writer.cache_file()),
        remote_cache: Some(RemoteCacheConfig {
            endpoint: endpoint.clone(),
            token: None,
            signing_key: "test-cache-secret".to_owned(),
            write: RemoteCacheWrite::ReadWrite,
            timeout_ms: RemoteCacheConfig::DEFAULT_TIMEOUT_MS,
        }),
        selectors: Vec::new(),
        ..CheckOptions::default()
    };
    let seeded = run_check(&fixture, &plan, &writer_opts).expect("seed remote cache");
    assert_eq!(seeded.cache_source, CacheSource::Cold);
    assert_eq!(seeded.cache_hits, 0);

    let reader_opts = CheckOptions {
        scope: FileScope::All,
        cache_mode: CacheMode::Enabled,
        cache_file: Some(reader.cache_file()),
        remote_cache: Some(RemoteCacheConfig::read_only(
            endpoint.clone(),
            "test-cache-secret",
        )),
        selectors: Vec::new(),
        ..CheckOptions::default()
    };
    let hydrated = run_check(&fixture, &plan, &reader_opts).expect("hydrate from remote cache");
    assert_eq!(hydrated.cache_source, CacheSource::Remote);
    assert_eq!(hydrated.cache_hits, seeded.files_scanned);
    assert_eq!(hydrated.diagnostics, seeded.diagnostics);

    let wrong_key = suite.scenario("wrong-key").expect("wrong-key dir");
    let wrong_key_opts = CheckOptions {
        scope: FileScope::All,
        cache_mode: CacheMode::Enabled,
        cache_file: Some(wrong_key.cache_file()),
        remote_cache: Some(RemoteCacheConfig::read_only(
            endpoint.clone(),
            "different-secret",
        )),
        selectors: Vec::new(),
        ..CheckOptions::default()
    };
    let rejected = run_check(&fixture, &plan, &wrong_key_opts).expect("reject forged remote cache");
    assert_eq!(rejected.cache_source, CacheSource::Cold);
    assert_eq!(rejected.cache_hits, 0);

    let empty_key = suite.scenario("empty-key").expect("empty-key dir");
    let empty_key_opts = CheckOptions {
        scope: FileScope::All,
        cache_mode: CacheMode::Enabled,
        cache_file: Some(empty_key.cache_file()),
        remote_cache: Some(RemoteCacheConfig::read_only(endpoint, "")),
        selectors: Vec::new(),
        ..CheckOptions::default()
    };
    let unkeyed = run_check(&fixture, &plan, &empty_key_opts).expect("reject unkeyed remote cache");
    assert_eq!(unkeyed.cache_source, CacheSource::Cold);
    assert_eq!(unkeyed.cache_hits, 0);

    let local_warm = run_check(&fixture, &plan, &reader_opts).expect("warm local after remote");
    assert_eq!(local_warm.cache_source, CacheSource::Local);
    assert_eq!(local_warm.cache_hits, seeded.files_scanned);

    plan.config_digest = "different-config-digest".to_owned();
    let missed = run_check(&fixture, &plan, &reader_opts).expect("config digest miss");
    assert_eq!(missed.cache_source, CacheSource::Cold);
    assert_eq!(missed.cache_hits, 0);
}

#[test]
fn warm_local_cache_seeds_empty_remote_when_write_enabled() {
    let fixture = fixture_dir("rules/rust/core");
    let suite = Suite::new("remote-cache-seed").expect("create suite");
    let local_dir = suite.scenario("local").expect("local dir");
    let remote_dir = suite.scenario("remote").expect("remote dir");
    let reader_dir = suite.scenario("reader").expect("reader dir");
    let plan = evaluate_plan(&fixture, &BuiltinPackSource).expect("plan");

    let local_only = CheckOptions {
        scope: FileScope::All,
        cache_mode: CacheMode::Enabled,
        cache_file: Some(local_dir.cache_file()),
        remote_cache: None,
        selectors: Vec::new(),
        ..CheckOptions::default()
    };
    let first = run_check(&fixture, &plan, &local_only).expect("populate local cache");
    assert_eq!(first.cache_source, CacheSource::Cold);

    let endpoint = format!("file://{}", remote_dir.path().display());
    let seed_opts = CheckOptions {
        scope: FileScope::All,
        cache_mode: CacheMode::Enabled,
        cache_file: Some(local_dir.cache_file()),
        remote_cache: Some(RemoteCacheConfig {
            endpoint: endpoint.clone(),
            token: None,
            signing_key: "seed-secret".to_owned(),
            write: RemoteCacheWrite::ReadWrite,
            timeout_ms: RemoteCacheConfig::DEFAULT_TIMEOUT_MS,
        }),
        selectors: Vec::new(),
        ..CheckOptions::default()
    };
    let seeded = run_check(&fixture, &plan, &seed_opts).expect("seed remote from warm local");
    assert_eq!(seeded.cache_source, CacheSource::Local);

    let hydrate_opts = CheckOptions {
        scope: FileScope::All,
        cache_mode: CacheMode::Enabled,
        cache_file: Some(reader_dir.cache_file()),
        remote_cache: Some(RemoteCacheConfig::read_only(endpoint, "seed-secret")),
        selectors: Vec::new(),
        ..CheckOptions::default()
    };
    let hydrated = run_check(&fixture, &plan, &hydrate_opts).expect("hydrate from seeded remote");
    assert_eq!(hydrated.cache_source, CacheSource::Remote);
    assert_eq!(hydrated.cache_hits, first.files_scanned);
}

#[test]
fn detects_parent_require_in_luau_via_treesitter() {
    let report = check_dir(&fixture_dir("rules/luau/parent-require"))
        .expect("rules/luau/parent-require must check");
    assert_snapshot!(
        "luau_parent_require_diagnostics",
        render_diagnostics(&report.diagnostics)
    );
}

#[test]
fn cli_check_emits_github_annotations_and_nonzero_exit_on_errors() {
    let fixture = fixture_dir("rules/rust/core");
    let fixture_str = fixture.display().to_string();
    let (code, stdout, stderr) = run_kiban_bin(&[
        "check",
        "--dir",
        &fixture_str,
        "--profile",
        "ci",
        "--no-cache",
    ]);

    assert_eq!(
        code,
        ExitCode::FAILURE,
        "kiban check must exit non-zero when error diagnostics exist"
    );
    assert!(
        stderr.is_empty(),
        "stderr must stay empty on normal check run"
    );
    assert_snapshot!("rust_core_github_annotations", stdout);
}

#[test]
fn extensionless_python_shebang_runs_without_bash_rules() {
    let suite = Suite::new("python-shebang").expect("create suite");
    let repo = suite.scenario("repo").expect("create scenario");

    repo.file(
        ".kiban/init.luau",
        indoc! {r#"
            rule "custom/no-eval" {
                lang = "python",
                on = "identifier",
                pattern = "eval",
                message = "avoid eval in python scripts",
            }
        "#},
    )
    .expect("write init.luau");

    repo.file(
        "bin/helper",
        indoc! {r#"
            #!/usr/bin/env python3
            eval("1 + 1")
        "#},
    )
    .expect("write python script");

    repo.file(
        "bin/shell_helper",
        indoc! {r#"
            #!/usr/bin/env bash
            eval "echo ok"
        "#},
    )
    .expect("write shell script");

    let report = check_dir(repo.path()).expect("check extensionless python shebang repo");
    assert_eq!(report.files_scanned, 1);
    assert_eq!(report.diagnostics.len(), 1);
    assert_eq!(report.diagnostics[0].rule_id, "custom/no-eval");
    assert_eq!(report.diagnostics[0].path, "bin/helper");
}
